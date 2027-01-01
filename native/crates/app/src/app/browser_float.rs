//! The browser floating over a thread's chat (`previewMiniPlayerStore.ts` and
//! `agentOpenedPreviews.ts`): which tab floats, where, and what makes it come and go.
//!
//! A pane has one socket, so the player is shown while the panel shows no page of its own.

use std::cell::Cell;

use talia_native_client::Action;
use talia_native_client::browser_float::{Composer, Edge, Frame, Room, SOURCE};
use talia_native_client::browser_settings;
use talia_native_client::devices::{Platform, Service};

use super::Main;
use super::browser::Live;
use super::devices::DeviceTab;
use super::notices::Notice;
use super::right::Surface;
use crate::look::{COLUMN_PAD, lane_pad};

/// A drag shorter than this is no drag yet (`HANDLE_TAP_SLOP_PX`).
const SLOP: f64 = 6.0;

/// What floats over a chat: there is one player for a thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Floated {
    Browser(String),
    Device(DeviceTab),
}

impl Floated {
    /// The panel shows it itself.
    fn is(&self, surface: &Surface) -> bool {
        match (self, surface) {
            (Self::Browser(tab), Surface::Browser(one)) => one == tab,
            (Self::Device(tab), Surface::Device(Some(one))) => one.target == tab.target,
            _ => false,
        }
    }
}

/// A thread's floating player: what is in it, and where and how wide it was put.
#[derive(Clone, Debug, PartialEq)]
pub struct Float {
    pub what: Floated,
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
    /// The space beside the conversation, set as the pane is drawn.
    pad: Cell<f32>,
    /// How wide the conversation is drawn, set with `pad`.
    conversation: Cell<f32>,
    /// The message area is under 320 points (`@max-[320px]/composer-surface`), set with `pad`.
    tight: Cell<bool>,
    grab: Option<Grab>,
}

impl Spot {
    fn pad(&self) -> f32 {
        self.pad.get().max(COLUMN_PAD)
    }

    /// The chat as the player keeps off its message field.
    #[must_use]
    pub fn room(&self, source: (f64, f64)) -> Room {
        let (width, height) = self.chat;
        // The field's column, as the composer lays it out.
        let pad = self.pad();
        let inside = (width - 2.0 * pad - 8.0).max(0.0);
        let field = inside.min(self.column);
        let left = pad + (inside - field) / 2.0;
        Room {
            source,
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
    /// What floats over the open thread's chat.
    #[must_use]
    pub fn float(&self) -> Option<&Float> {
        let thread = self.thread_id()?;
        let float = self.floats.get(thread)?;
        match &float.what {
            Floated::Browser(tab) => {
                self.browser_tab(tab)?;
            }
            Floated::Device(tab) => {
                let service = self.devices.service.as_ref()?;
                service.session(thread, &tab.target)?;
            }
        }
        Some(float)
    }

    /// The floating browser's tab, while it is on the screen: over the chat, and not where a pane
    /// shows it.
    #[must_use]
    pub fn floating_tab(&self) -> Option<&str> {
        if self.page().is_some() || self.held().is_some() {
            return None;
        }
        let what = &self.float()?.what;
        let Floated::Browser(tab) = what else {
            return None;
        };
        (!self.shows_beside(|one| what.is(one))).then_some(tab)
    }

    /// The floating device, while it is on the screen. A pane watches one device, so none floats
    /// while the panel shows one.
    #[must_use]
    pub fn floating_device(&self) -> Option<&DeviceTab> {
        if self.page().is_some() || self.held().is_some() {
            return None;
        }
        let Floated::Device(tab) = &self.float()?.what else {
            return None;
        };
        let docked = |one: &Surface| matches!(one, Surface::Device(_));
        (!self.shows_beside(docked)).then_some(tab)
    }

    /// The shape of what floats: of a device, its picture's, or a phone's while there is none.
    fn float_source(&self, what: &Floated) -> (f64, f64) {
        let Floated::Device(tab) = what else {
            return SOURCE;
        };
        let live = self.device.live.as_ref();
        let live = live.filter(|live| live.target == tab.target);
        match live.and_then(|live| live.size) {
            Some((width, height)) => (width.into(), height.into()),
            None if tab.platform == Platform::Ios => (9.0, 19.5),
            None => (9.0, 20.0),
        }
    }

    /// Something stands beside the open thread's conversation.
    fn beside_shown(&self) -> bool {
        self.shows_beside(|one| !matches!(one, Surface::Terminal(_)))
    }

    /// The tab whose page is on the screen, in the panel or floating.
    /// None where nobody sees it, of a server put aside or a pane that is not drawn: with its
    /// socket closed, the server ends a marking and the person's control.
    pub(super) fn watched_tab(&self) -> Option<&str> {
        { self.shown_browser_tab().or_else(|| self.floating_tab()) }
            .filter(|_| !self.aside && self.is_drawn())
    }

    /// The player's frame over the chat, once the chat has been laid out.
    #[must_use]
    pub fn float_frame(&self) -> Option<Frame> {
        let float = self.float()?;
        let room = self.page.float.room(self.float_source(&float.what));
        (room.width > 0.0 && room.height > 0.0).then(|| room.frame(float.width, float.at))
    }

    /// Keeps the player's place when something else takes it.
    fn float_in(&mut self, thread: String, what: Floated) {
        let float = self.floats.entry(thread).or_insert_with(|| Float {
            what: what.clone(),
            at: None,
            width: None,
        });
        float.what = what;
    }

    /// "Float preview over chat": the tab goes over the chat, and the panel goes. Asked for, so
    /// whatever "Auto-show floating preview" says.
    pub fn float_browser(&mut self, tab: &str) {
        self.float_over_chat(Floated::Browser(tab.to_owned()));
    }

    /// "Float device over chat", the same for a device.
    pub fn float_device(&mut self, tab: DeviceTab) {
        self.float_over_chat(Floated::Device(tab));
    }

    fn float_over_chat(&mut self, what: Floated) {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        // A device is named first: what is drawn anew as the panel goes keeps its stream. A page
        // is named after, or the panel's going would float what was in front of it instead.
        if let Floated::Device(tab) = &what {
            self.float_in(thread.clone(), what.clone());
            self.hand_device_to_chat(&thread, tab);
        }
        // A terminal stays where it is: what is floated was not in its place.
        let terminal = matches!(self.surface(), Some(Surface::Terminal(_)));
        if let Some(tab) = self.window_off_panel().filter(|_| !terminal) {
            // It covers the chat, or stands below it. On the way its pane closes, or shows no
            // thread for a moment, and either would close the page's socket: it is held meanwhile.
            let live = self.page.live.take_if(|live| {
                matches!(&what, Floated::Browser(tab) if live.thread == thread && live.tab == *tab)
            });
            self.show_talk_before(&tab);
            if let Some(live) = live {
                self.give_socket_to_chat(&thread, live);
            }
        } else if self.beside_shown() {
            // Before the panel's pane closes, also where it would not float by itself.
            if let Floated::Browser(tab) = &what {
                self.hand_socket_to_chat(&thread, tab);
            }
            self.toggle_side_tabs();
        }
        // After the panel has gone, which floats what was in front of it.
        self.float_in(thread, what);
        self.sync_browser();
        self.sync_devices();
    }

    pub fn close_float(&mut self) {
        if let Some(thread) = self.thread_id().map(str::to_owned) {
            self.floats.remove(&thread);
            self.sync_browser();
            self.sync_devices();
        }
    }

    /// "Open preview in right panel".
    pub fn dock_float(&mut self) {
        let Some(what) = self.float().map(|float| float.what.clone()) else {
            return;
        };
        self.close_float();
        self.open_surface(match what {
            Floated::Browser(tab) => Surface::Browser(tab),
            Floated::Device(tab) => Surface::Device(Some(tab)),
        });
    }

    /// What stood beside the conversation was put away with this in front: a browser's page
    /// floats instead of going, unless "Auto-show floating preview" is off.
    pub(super) fn float_on_close(&mut self, thread: &str, surface: Option<&str>) {
        let Some(tab) = surface.and_then(|one| one.strip_prefix("browser:")) else {
            return;
        };
        let auto = browser_settings::floats_by_itself(self.device());
        if auto && !self.browser_url(thread, tab).is_empty() {
            self.float_in(thread.to_owned(), Floated::Browser(tab.to_owned()));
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
        self.in_pane(to, |main| main.take_socket(live));
    }

    /// A socket that no pane has goes to the conversation's, or is closed where there is none.
    fn give_socket_to_chat(&mut self, thread: &str, live: Live) {
        match self.pane_of(thread) {
            Some(to) => {
                self.in_pane(to, |main| main.take_socket(live));
            }
            None => self.act(Action::Unwatch {
                number: live.number(),
            }),
        }
    }

    /// The pane goes on with this socket. What floats there already is left as any page is.
    fn take_socket(&mut self, live: Live) {
        if let Some(said) = self.leave_watched_page() {
            self.notify(Notice::error(said));
        }
        self.page.live = Some(live);
    }

    /// The conversation's pane takes part in the device's stream before the panel's pane goes,
    /// so that the picture stays.
    fn hand_device_to_chat(&mut self, thread: &str, tab: &DeviceTab) {
        let chat = |main: &Self| main.held().is_none() && main.thread_id() == Some(thread);
        let to = { self.panes().into_iter() }.find(|id| self.with_pane(*id, chat) == Some(true));
        if let Some(to) = to {
            self.in_pane(to, |main| {
                if main.device.live.is_none() {
                    main.join_watching(thread, &tab.target);
                }
            });
        }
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
            self.float_in(thread.to_owned(), Floated::Browser(tab));
        }
    }

    /// The player goes when the panel shows what is in it, and when that is gone.
    pub(super) fn settle_float(&mut self) {
        let Some(thread) = self.thread_id() else {
            return;
        };
        let Some(float) = self.floats.get(thread) else {
            return;
        };
        let docked = self.shows_beside(|one| float.what.is(one));
        // A device whose session ends is taken away by the snapshot that says so
        // (`unfloat_ended`): one that was just opened may not be in a snapshot yet.
        let gone = matches!(&float.what, Floated::Browser(tab)
            if self.browser_listed(thread) && self.browser_tab(tab).is_none());
        if docked || gone {
            let thread = thread.to_owned();
            self.floats.remove(&thread);
        }
    }

    /// The sessions that were there and are not in `now` take their floating players with them.
    pub(super) fn unfloat_ended(&mut self, now: &Service) {
        let Some(before) = &self.devices.service else {
            return;
        };
        self.floats.retain(|thread, float| {
            let Floated::Device(tab) = &float.what else {
                return true;
            };
            before.session(thread, &tab.target).is_none()
                || now.session(thread, &tab.target).is_some()
        });
    }

    /// The space beside the conversation and its message field.
    #[must_use]
    pub fn lane_pad(&self) -> f32 {
        self.page.float.pad()
    }

    /// The message area is too narrow for every word on it.
    pub(crate) fn lane_is_tight(&self) -> bool {
        self.page.float.tight.get()
    }

    /// The conversation is drawn this wide now.
    pub(crate) fn conversation_is(&self, wide: f32) {
        let pad = lane_pad(wide);
        self.page.float.pad.set(pad);
        self.page.float.conversation.set(wide);
        let tight = wide > 0.0 && wide - 2.0 * pad < 320.0;
        self.page.float.tight.set(tight);
    }

    /// How wide the conversation is drawn, once it is.
    pub(crate) fn conversation_width(&self) -> Option<f32> {
        Some(self.page.float.conversation.get()).filter(|wide| *wide > 0.0)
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
        let source = self
            .float()
            .map_or(SOURCE, |float| self.float_source(&float.what));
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
            ..self.page.float.room(source)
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

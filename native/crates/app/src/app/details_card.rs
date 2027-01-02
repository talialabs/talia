//! The parts of the details card: dev servers, automations, tasks, repositories, load, context: the state, and what changes it.

use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::{Value, json};
use talia_native_client::attached::Source;
use talia_native_client::browser::stream::Seen;
use talia_native_client::browser::{self, LocalServer};
use talia_native_client::connection::{State as Connection, WayOut};
use talia_native_client::details_card::forward::{self, Forward, Told, Why};
use talia_native_client::details_card::load::{self, Gauge};
use talia_native_client::details_card::tasks::Step;
use talia_native_client::details_card::{
    self, OPERATE, PREVIEW, TERMINAL, automations, forwarded_url, items,
};
use talia_native_client::places::actions::address;
use talia_native_client::preferences::DETAILS_OPEN;
use talia_native_client::pull_review;
use talia_native_client::scheduled::{self, Task};
use talia_native_client::time::Millis;
use talia_native_client::{Action, Call, Refusal, usage};

use super::notices::Notice;
use super::{Main, PaneId};

/// The numbers of the forwards, apart from the browser's and the devices'.
pub const WATCHES: u64 = 1 << 33;
/// How many servers the card lists before it is asked for more.
pub const PAGE: usize = 4;
/// The title of the section, and how it is remembered closed.
pub const SERVERS: &str = "Servers";
/// Whether the context's parts are listed. The web app's key, kept as it keeps it: absent is closed.
const BREAKDOWN: &str = "thread-details:collapsed:Context breakdown";

/// How long the server has for the load of its machine.
const LOAD_WITHIN: Duration = Duration::from_secs(5);
/// Longer than this after it was due, the load was not being watched.
const LOAD_LATE: Millis = 5_000;

/// A port that is forwarded, or about to be.
#[derive(Debug)]
struct Forwarding {
    number: u64,
    /// The port of this machine, once it is listened on.
    local: Option<u16>,
    /// The address to open in the system's browser once it is. Only while the press that asked
    /// for it is in front: see [`Main::drop_opens`].
    then_open: Option<String>,
    /// Say so when it is listened on: it was asked for where nothing shows it.
    tell: bool,
}

#[derive(Default)]
pub struct State {
    /// What `/api/auth/session` answered.
    session: Option<Value>,
    session_asked: bool,
    /// The last answer was none: asked again with the next list of servers, or when pressed.
    session_failed: bool,
    watches: u64,
    /// The watch that asks whose machine the server is.
    probe: Option<u64>,
    /// Whether the server's loopback is this machine's.
    shares: Option<bool>,
    /// By the port of the server's machine.
    forwards: BTreeMap<u16, Forwarding>,
    /// The server that is being stopped: its process and port.
    stopping: Option<(u32, u16)>,
    /// How many servers are listed, of which thread.
    shown: Option<(String, usize)>,
    /// Addresses for the system's browser, taken by whoever has the window at hand.
    to_open: Vec<String>,
    /// The forwards of the servers that are not shown.
    pub(super) elsewhere: Vec<super::forwards::Elsewhere>,
    /// Whether the menu that chooses the card's parts is open, and where it was asked for.
    menu: Option<Option<(f32, f32)>>,
    /// The thread whose tasks are listed in full.
    tasks_open: Option<String>,
    /// Where each block was last drawn; one that draws nothing has no height.
    drawn: BTreeMap<&'static str, [f32; 4]>,
    /// A block that is picked up, and the one it is over.
    carried: Option<(&'static str, &'static str)>,
    load: Load,
    /// The thread whose automations are listed in full.
    automations_open: Option<String>,
}

/// The load of the server's machine, while the card shows it.
#[derive(Default)]
struct Load {
    heard: Option<load::Resources>,
    asking: bool,
    /// When it is asked again.
    due: Option<Millis>,
    /// Counts up when it is no longer watched: an answer to an earlier question is none.
    watch: u64,
}

impl Main {
    /// The pane whose conversation the card is about, also one that is yet to begin: that of the
    /// thread the keyboard is with, a terminal or a diff of it included, or else the only
    /// conversation on the screen. The usage lies over it as the settings do: without the card under
    /// it the conversation would be wide there, and slide back when the usage closes.
    pub(crate) fn card_pane(&self) -> Option<PaneId> {
        let talks = |main: &Self| {
            main.held().is_none()
                && main.pane_page().is_none()
                && !main.on_new_tab()
                && main.thread_row().is_some()
        };
        let columns = self.pane_columns();
        let shown = columns.iter().flat_map(|column| column.panes.iter());
        let shown: Vec<PaneId> = shown.map(|(pane, _)| *pane).collect();
        let talking = |pane: &PaneId| self.with_pane(*pane, talks) == Some(true);
        let own = self.talk_pane();
        if shown.contains(&own) && talking(&own) {
            return Some(own);
        }
        let mut others = shown.into_iter().filter(talking);
        let one = others.next()?;
        others.next().is_none().then_some(one)
    }

    /// The list has not come yet, and the thread that it opens has the card beside it.
    pub(crate) fn card_to_come(&self) -> bool {
        !self.view.shell.loaded
            && self.thread_row().is_none()
            && self.held().is_none()
            && self.pane_page().is_none()
            && !self.on_new_tab()
            && !self.details_hidden()
    }

    /// The buttons of the window's corner lie over the end of this pane's row of tabs, which
    /// leaves them so much room: that of the upper pane of the last column of the window,
    /// whichever server has it.
    pub(crate) fn under_corner(&self) -> f32 {
        let columns = self.columns(|pane| Some(pane.id == self.place()));
        let corner = columns.last().and_then(|column| column.panes.first());
        if corner.is_none_or(|(own, _)| *own) {
            self.corner_room.get()
        } else {
            0.0
        }
    }

    /// In a narrow window without the list, the button that shows it lies over the start of the row
    /// of tabs of the upper pane of the window's first column, which leaves it so much room.
    pub(crate) fn under_rail(&self) -> f32 {
        let columns = self.columns(|pane| Some(pane.id == self.place()));
        let first = columns.first().and_then(|column| column.panes.first());
        if first.is_none_or(|(own, _)| *own) {
            self.rail_room.get()
        } else {
            0.0
        }
    }

    /// The card is open over the window, for the thread that is worked for.
    #[must_use]
    pub fn card_floats(&self) -> bool {
        !self.card_inline.get()
            && self.card_floating.is_some()
            && self.card_floating.as_deref() == self.thread_id()
    }

    /// Nobody sees the card, so nothing is asked for it.
    #[must_use]
    pub(crate) fn card_hidden(&self) -> bool {
        self.details_hidden() && !self.card_floats()
    }

    /// The card is on the screen, if its server is the one with the keyboard.
    #[must_use]
    pub(crate) fn card_drawn(&self) -> bool {
        if self.card_inline.get() {
            !self.details_hidden()
        } else {
            self.card_floats()
        }
    }

    /// The card has no place beside the open thread: the person put it away there, or it starts
    /// that way.
    #[must_use]
    pub fn details_hidden(&self) -> bool {
        let chosen = self.details_put.get(self.thread_id().unwrap_or_default());
        chosen
            .copied()
            .unwrap_or_else(|| !self.device().on(DETAILS_OPEN))
    }

    /// Puts the card of the open thread away, or brings it back.
    pub fn hide_details(&mut self, hidden: bool) {
        let thread = self.thread_id().unwrap_or_default().to_owned();
        self.details_put.insert(thread, hidden);
    }

    /// The button and the key: beside the conversation the card is put away and brought back,
    /// and without a place there it is opened over the window and closed. False where no
    /// conversation is on the screen.
    pub fn toggle_card(&mut self) -> bool {
        // Nobody would see it change under the usage.
        if self.covers_panes() {
            return false;
        }
        let Some(pane) = self.card_pane() else {
            return false;
        };
        self.in_pane(pane, |main| {
            if main.card_inline.get() {
                main.hide_details(!main.details_hidden());
            } else {
                let open = main.card_floats();
                main.card_floating = main.thread_id().filter(|_| !open).map(str::to_owned);
            }
            main.sync_card();
        });
        true
    }

    pub fn close_floating_card(&mut self) {
        self.card_floating = None;
        self.sync_card();
    }

    /// The card lists this thread's servers, or the palette may, so their list is followed.
    #[must_use]
    pub(super) fn wants_servers(&self) -> bool {
        let listed = !self.card_hidden() && self.card_shows("servers");
        self.palette().is_some() || listed && self.thread_row().is_some()
    }

    /// Whether the card has this item.
    #[must_use]
    pub fn card_shows(&self, id: &str) -> bool {
        items::visible(&self.device().value(items::SHOWN), id)
    }

    /// What the menu offers: each item's id, its name, and whether it is on the card.
    #[must_use]
    pub fn details_items(&self) -> Vec<(&'static str, &'static str, bool)> {
        { items::ITEMS.iter() }
            .map(|(id, label, _)| (*id, *label, self.card_shows(id)))
            .collect()
    }

    pub fn show_on_card(&mut self, id: &str, shown: bool) {
        let next = items::set(&self.device().value(items::SHOWN), id, shown);
        let empty = next.as_object().is_some_and(serde_json::Map::is_empty);
        self.keep_preference(items::SHOWN, if empty { Value::Null } else { next });
        // What is shown now may want something of the server.
        self.sync_card();
    }

    /// Asks for what the card shows now, and lets go of what it does not.
    pub(crate) fn sync_card(&mut self) {
        self.sync_browser();
        self.sync_scheduled();
        self.sync_details_card();
        self.follow_repositories();
    }

    /// The card's blocks, in the order they stand in.
    #[must_use]
    pub fn card_order(&self) -> Vec<&'static str> {
        items::order(&self.device().value(items::ORDER))
    }

    /// Moves a block to where `target` stands.
    pub fn move_card_block(&mut self, id: &str, target: &str) {
        let next = items::moved(&self.card_order(), id, target);
        let first = next.as_array().is_some_and(Vec::is_empty);
        self.keep_preference(items::ORDER, if first { Value::Null } else { next });
    }

    /// A block was drawn at `rect`.
    pub fn card_block_drawn(&mut self, block: &'static str, rect: [f32; 4]) {
        self.details_card.drawn.insert(block, rect);
    }

    /// The block that is picked up, and the one it is over.
    #[must_use]
    pub fn card_carried(&self) -> Option<(&'static str, &'static str)> {
        self.details_card.carried
    }

    /// Where a block was last drawn.
    #[must_use]
    pub fn card_block_at(&self, block: &str) -> Option<[f32; 4]> {
        self.details_card.drawn.get(block).copied()
    }

    pub fn pick_up_block(&mut self, block: &'static str) {
        self.details_card.carried = Some((block, block));
    }

    /// The pointer that carries a block is at `y`.
    pub fn carry_block_to(&mut self, y: f32) {
        let under = self.card_order().into_iter().find(|block| {
            self.card_block_at(block)
                .is_some_and(|[_, top, _, height]| y >= top && y < top + height)
        });
        if let (Some((_, over)), Some(under)) = (&mut self.details_card.carried, under) {
            *over = under;
        }
    }

    /// Down or up among the blocks that draw something.
    pub fn carry_block_on(&mut self, down: bool) {
        let shown: Vec<&'static str> = { self.card_order().into_iter() }
            .filter(|block| self.card_block_at(block).is_some_and(|rect| rect[3] > 0.0))
            .collect();
        let Some((_, over)) = self.details_card.carried else {
            return;
        };
        let Some(at) = shown.iter().position(|block| *block == over) else {
            return;
        };
        let next = if down { at + 1 } else { at.saturating_sub(1) };
        if let Some(next) = shown.get(next)
            && let Some((_, over)) = &mut self.details_card.carried
        {
            *over = next;
        }
    }

    /// Puts the carried block where it is, or back.
    pub fn put_down_block(&mut self, moved: bool) {
        if let Some((block, over)) = self.details_card.carried.take()
            && moved
            && block != over
        {
            self.move_card_block(block, over);
        }
    }

    /// Nothing on the card was changed from how it starts.
    #[must_use]
    pub fn card_is_first(&self) -> bool {
        items::is_default(&self.device().value(items::SHOWN))
            && items::is_first_order(&self.card_order())
    }

    pub fn reset_card(&mut self) {
        self.keep_preference(items::SHOWN, Value::Null);
        self.keep_preference(items::ORDER, Value::Null);
        self.sync_card();
    }

    /// Whether the menu of the card's items is open, and where the pointer asked for it.
    #[must_use]
    pub fn card_menu(&self) -> Option<Option<(f32, f32)>> {
        self.details_card.menu
    }

    pub fn open_card_menu(&mut self, at: Option<(f32, f32)>) {
        self.details_card.menu = Some(at);
    }

    pub fn close_card_menu(&mut self) {
        self.details_card.menu = None;
    }

    /// The card says why it lists no repository: the thread's folder is none, and its project
    /// tracks folders that the thread changes in place.
    #[must_use]
    pub fn repositories_explained(&self) -> bool {
        // Where one can be added, the row for that says enough.
        self.card_shows("repositories")
            && self.reaches_tracked()
            && !self.offers_repositories()
            && self.repositories().is_empty()
            // A task folder's plain project folder can lie in someone else's repository.
            && self.git().is_some_and(|status| {
                !status.is_repo
                    || self
                        .task_folder()
                        .is_some_and(|task| !task.project_is_worktree)
            })
    }

    /// The card has the thread's automations, so the tasks are followed.
    #[must_use]
    pub(super) fn wants_automations(&self) -> bool {
        !self.card_hidden()
            && self.settings_page().is_none()
            && self.card_shows("automations")
            && self.thread_row().is_some()
    }

    /// The scheduled tasks whose runs go to the open thread, by what acts next.
    #[must_use]
    pub fn automations(&self) -> Vec<&Task> {
        match (self.scheduled(), self.thread_id()) {
            (Some(list), Some(thread)) => automations::bound(&list.tasks, thread),
            _ => Vec::new(),
        }
    }

    #[must_use]
    pub fn automations_listed(&self) -> bool {
        let open = self.details_card.automations_open.as_deref();
        self.thread_id().is_some() && open == self.thread_id()
    }

    pub fn toggle_automations(&mut self) {
        self.details_card.automations_open = if self.automations_listed() {
            None
        } else {
            self.thread_id().map(str::to_owned)
        };
    }

    /// What the server said this session may do, once it has.
    pub(super) fn known_session(&self) -> Option<&Value> {
        self.details_card.session.as_ref()
    }

    /// The server has said what this session may do, and changing threads is not part of it.
    #[must_use]
    pub fn session_denies_operate(&self) -> bool {
        self.details_card.session.is_some() && !self.may_operate()
    }

    /// The same of changing what a repository has (`source-control:write`).
    #[must_use]
    pub fn session_denies_write(&self) -> bool {
        self.details_card.session.is_some() && !self.may_write_code()
    }

    /// The session may change what a repository has.
    #[must_use]
    pub fn may_write_code(&self) -> bool {
        let session = self.details_card.session.as_ref();
        session.is_some_and(pull_review::may_write)
    }

    /// The session may run and pause them.
    #[must_use]
    pub fn may_operate(&self) -> bool {
        self.card_may(OPERATE)
    }

    /// One of them has a change under way: one at a time.
    #[must_use]
    pub fn automations_busy(&self) -> bool {
        let mut bound = self.automations().into_iter();
        bound.any(|task| self.task_is_busy(&task.id))
    }

    pub fn run_automation(&mut self, id: &str) {
        if self.may_operate() && !self.automations_busy() {
            let payload = scheduled::task(id);
            self.change_task(id, scheduled::RUN_NOW, payload, "Could not run automation");
        }
    }

    pub fn switch_automation(&mut self, id: &str, enabled: bool) {
        if self.may_operate() && !self.automations_busy() {
            let payload = scheduled::set_enabled(id, enabled);
            let failed = "Could not update automation";
            self.change_task(id, scheduled::SET_ENABLED, payload, failed);
        }
    }

    /// The card has the load of the server's machine, so it is asked for.
    fn wants_load(&self) -> bool {
        !self.card_hidden()
            && self.card_shows("machineLoad")
            && self.thread_row().is_some()
            && matches!(self.view.connection, Connection::Connected { .. })
    }

    /// Asks for the load again when that is due, and says when it next is. A test gives its own time.
    #[doc(hidden)]
    pub fn load_tick(&mut self, now: Millis) -> Option<Millis> {
        if !self.wants_load() {
            self.forget_load();
            return None;
        }
        if self.threads.closed {
            return None;
        }
        let load = &mut self.details_card.load;
        let first = load.due.is_none();
        match load.due {
            Some(due) if due > now => return Some(due),
            // Nobody asked in the meantime, so what was heard is old.
            Some(due) if now - due > LOAD_LATE => load.heard = None,
            _ => {}
        }
        // The first time, what showed it may have asked and have its answer.
        if !first || load.heard.is_none() {
            self.ask_load();
        }
        let due = now + load::EVERY_MS;
        self.details_card.load.due = Some(due);
        Some(due)
    }

    fn forget_load(&mut self) {
        let watch = self.details_card.load.watch + 1;
        self.details_card.load = Load {
            watch,
            ..Load::default()
        };
    }

    fn ask_load(&mut self) {
        if std::mem::replace(&mut self.details_card.load.asking, true) {
            return;
        }
        let watch = self.details_card.load.watch;
        let call = Call::read(load::RESOURCES, json!({})).within(LOAD_WITHIN);
        self.call(call, move |main, answer| {
            let held = &mut main.details_card.load;
            if held.watch == watch {
                held.asking = false;
                held.heard = answer
                    .ok()
                    .and_then(|answer| serde_json::from_value(answer).ok());
            }
        });
    }

    /// The gauges of the server's machine; none until it has said its load.
    #[must_use]
    pub fn load_gauges(&self) -> Option<Vec<Gauge>> {
        let heard = self.details_card.load.heard.as_ref()?;
        let pressure = &self.server_config().value()["hostPressure"];
        let pressure = serde_json::from_value(pressure.clone()).unwrap_or_default();
        Some(load::gauges(heard, &pressure))
    }

    /// The steps of the agent's task list in the open thread.
    #[must_use]
    pub fn tasks(&self) -> Option<&[Step]> {
        self.thread()?.tasks.as_deref()
    }

    #[must_use]
    pub fn tasks_listed(&self) -> bool {
        self.thread_id().is_some() && self.details_card.tasks_open.as_deref() == self.thread_id()
    }

    pub fn toggle_tasks(&mut self) {
        self.details_card.tasks_open = if self.tasks_listed() {
            None
        } else {
            self.thread_id().map(str::to_owned)
        };
    }

    /// The servers that a terminal or the agent of the open thread started.
    #[must_use]
    pub fn thread_servers(&self) -> Vec<&LocalServer> {
        let Some(thread) = self.thread_id() else {
            return Vec::new();
        };
        let servers = self.local_servers().iter();
        servers.filter(|server| server.of(thread)).collect()
    }

    /// Asks what the servers' buttons take, once there are servers to show them for.
    pub(super) fn sync_details_card(&mut self) {
        // Signed out there: the forwards were given by that session.
        if let Connection::Blocked {
            way_out: WayOut::Pair | WayOut::SignIn,
            ..
        } = self.view.connection
        {
            self.end_forwards();
        }
        if !matches!(self.view.connection, Connection::Connected { .. }) {
            // Another connection answers these again.
            self.forget_load();
            self.details_card.session_asked = false;
            self.details_card.session_failed = false;
            self.details_card.shares = None;
            if let Some(number) = self.details_card.probe.take() {
                self.act(Action::Unwatch { number });
            }
            return;
        }
        if !self.thread_servers().is_empty()
            || !self.automations().is_empty()
            // The list to add a repository from is offered by what the session may read.
            || (self.card_shows("repositories") && self.reaches_tracked())
            // "Resume thread" is off for a session that may not.
            || self.thread().is_some_and(|thread| thread.continuation.is_some())
        {
            self.ask_what_is_allowed();
        }
        // Shown just now: nothing else would ask before the next time something happens.
        // From then on the timer asks, so that one that was turned down is not asked for with
        // every change.
        let load = &self.details_card.load;
        if load.heard.is_none() && load.due.is_none() && self.wants_load() {
            self.ask_load();
        }
    }

    /// Asks the server what this session may do and, where it may reach ports, whose machine the
    /// server is.
    pub(super) fn ask_what_is_allowed(&mut self) {
        if !matches!(self.view.connection, Connection::Connected { .. }) {
            return;
        }
        if !self.details_card.session_asked {
            self.details_card.session_asked = true;
            self.get_file(
                Source::Own(usage::SESSION.to_owned()),
                |_| None,
                |main, file| {
                    main.details_card.session = file
                        .ok()
                        .and_then(|file| serde_json::from_slice(&file.bytes).ok());
                    // A check that failed grants nothing. Not asked again at once: that would
                    // ask without end of a server that cannot say.
                    main.details_card.session_failed = main.details_card.session.is_none();
                    if !main.details_card.session_failed {
                        main.ask_what_is_allowed();
                    }
                },
            );
        }
        if self.may_forward_ports() && self.details_card.probe.is_none() {
            let number = self.next_watch();
            self.details_card.probe = Some(number);
            self.act(Action::Forward {
                number,
                forward: Forward::Probe,
            });
        }
    }

    /// The check of what this session may do failed.
    #[must_use]
    pub fn check_failed(&self) -> bool {
        self.details_card.session_failed
    }

    /// Asks once more, after a check that failed.
    pub fn check_again(&mut self) {
        if std::mem::take(&mut self.details_card.session_failed) {
            self.details_card.session_asked = false;
            self.sync_details_card();
        }
    }

    fn next_watch(&mut self) -> u64 {
        self.details_card.watches += 1;
        WATCHES + self.details_card.watches
    }

    pub(super) fn card_may(&self, scope: &str) -> bool {
        let session = self.details_card.session.as_ref();
        session.is_some_and(|session| details_card::may(session, scope))
    }

    /// The session may open pages in the server's browser.
    #[must_use]
    pub fn may_open_servers(&self) -> bool {
        self.card_may(PREVIEW)
    }

    /// The server can end this one, and the session may ask it to.
    #[must_use]
    pub fn may_stop_server(&self, server: &LocalServer) -> bool {
        server.pid.is_some()
            && self.card_may(TERMINAL)
            && details_card::can_stop(self.server_config().value())
    }

    /// The server lets this session reach its ports.
    fn may_forward_ports(&self) -> bool {
        self.card_may(TERMINAL) && details_card::may_forward(self.server_config().value())
    }

    /// A port can be forwarded: the server lets, and it runs on another machine.
    #[must_use]
    pub fn can_forward(&self) -> bool {
        self.may_forward_ports() && self.details_card.shares == Some(false)
    }

    /// A press may forward: the server lets, and it is not known to be this computer.
    #[must_use]
    pub fn may_come_to_forward(&self) -> bool {
        self.may_forward_ports() && self.details_card.shares != Some(true)
    }

    /// The port of this machine that `port` of the server's is forwarded to.
    #[must_use]
    pub fn forwarded_to(&self, port: u16) -> Option<u16> {
        self.details_card.forwards.get(&port)?.local
    }

    /// The forward of this port is being made. That takes some seconds when the server goes away
    /// meanwhile, in which it can be stopped. Others cannot be begun then: whether the server is on
    /// this computer is not known until it is back.
    #[must_use]
    pub fn is_forwarding(&self, port: u16) -> bool {
        { self.details_card.forwards.get(&port) }.is_some_and(|one| one.local.is_none())
    }

    #[must_use]
    pub fn stopping_server(&self) -> Option<(u32, u16)> {
        self.details_card.stopping
    }

    /// How many of the thread's servers are listed.
    #[must_use]
    pub fn servers_shown(&self) -> usize {
        let thread = self.thread_id();
        let shown = self.details_card.shown.as_ref();
        shown
            .filter(|(of, _)| thread == Some(of.as_str()))
            .map_or(PAGE, |(_, count)| *count)
    }

    /// "Show more", or back to the first ones when all are shown.
    pub fn more_servers(&mut self) {
        let all = self.thread_servers().len();
        let shown = self.servers_shown();
        let next = if shown < all { shown + PAGE } else { PAGE };
        if let Some(thread) = self.thread_id() {
            self.details_card.shown = Some((thread.to_owned(), next));
        }
    }

    /// The section of this title is closed, as it was left.
    #[must_use]
    pub fn section_closed(&self, title: &str) -> bool {
        self.device().on(&collapsed(title))
    }

    pub fn toggle_section(&mut self, title: &str) {
        let closed = self.section_closed(title);
        self.keep_preference(&collapsed(title), Value::Bool(!closed));
    }

    /// Where the folds of the session and week rows are kept: for this server and login.
    fn limit_folds(&self) -> String {
        let environment = self.server_config().value()["environment"]["environmentId"].as_str();
        let environment = environment.unwrap_or(&self.origin);
        let instance = self.usage_account().map(|(one, _)| one);
        let of = serde_json::json!([environment, instance]);
        format!("thread-details:collapsed-limits:{of}")
    }

    /// Whether the rows of `group` are shown; `at_first` while nobody has said.
    #[must_use]
    pub fn limits_open(&self, group: &str, at_first: bool) -> bool {
        let shut = self.device().value(&self.limit_folds())[group].as_bool();
        shut.map_or(at_first, |shut| !shut)
    }

    pub fn toggle_limits(&mut self, group: &str, at_first: bool) {
        let shut = self.limits_open(group, at_first);
        let (key, group) = (self.limit_folds(), group.to_owned());
        self.change_preference(&key, move |kept| {
            let mut folds = kept.as_object().cloned().unwrap_or_default();
            folds.insert(group, Value::Bool(shut));
            Value::Object(folds)
        });
    }

    #[must_use]
    pub fn breakdown_shown(&self) -> bool {
        self.device().value(BREAKDOWN) == Value::Bool(false)
    }

    pub fn toggle_breakdown(&mut self) {
        let kept = if self.breakdown_shown() {
            Value::Null
        } else {
            Value::Bool(false)
        };
        self.keep_preference(BREAKDOWN, kept);
    }

    /// Opens a server in the browser tab, or `outside` in the system's browser. What is returned is
    /// an address to open there at once.
    pub fn open_server(&mut self, port: u16, url: &str, outside: bool) -> Option<String> {
        if !self.may_open_servers() {
            return None;
        }
        if !outside && self.browser_supported() {
            if let Some(thread) = self.thread_id().map(str::to_owned) {
                let failed = |refusal: &Refusal| {
                    Notice::error("Unable to open preview").text(refusal.text.clone())
                };
                self.new_browser_tab_in(thread, Some(url.to_owned()), failed);
            }
            return None;
        }
        // This computer's own server: its address reaches it as it is, however it was paired.
        if self.details_card.shares == Some(true) {
            return Some(url.to_owned());
        }
        // Another machine's loopback is reached through a forward. Making one asks first whose
        // machine it is.
        if self.may_forward_ports() {
            return self.forward_port(port, Some(url.to_owned()));
        }
        if let Some(address) = address::outside(url, &self.origin) {
            return Some(address);
        }
        let why = format!(
            "localhost:{port} runs on another machine, and port forwarding isn't available for it \
             right now."
        );
        self.notify(Notice::error("Unable to open in browser").text(why));
        None
    }

    /// Forwards `port` of the server's machine, and then opens `then_open` through it. What is
    /// returned can be opened at once: the port was forwarded already.
    pub fn forward_port(&mut self, port: u16, then_open: Option<String>) -> Option<String> {
        self.forward_by(port, then_open, Forward::Port(port))
    }

    /// [`Main::forward_port`] with the way named: a test's server is on this computer, and its
    /// port is forwarded without the question.
    #[doc(hidden)]
    pub fn forward_by(
        &mut self,
        port: u16,
        then_open: Option<String>,
        forward: Forward,
    ) -> Option<String> {
        if let Some(one) = self.details_card.forwards.get_mut(&port) {
            match one.local {
                Some(local) => return then_open.and_then(|url| forwarded_url(local, &url)),
                None => one.then_open = then_open.or_else(|| one.then_open.take()),
            }
            return None;
        }
        let number = self.next_watch();
        let one = Forwarding {
            number,
            local: None,
            then_open,
            tell: false,
        };
        self.details_card.forwards.insert(port, one);
        self.act(Action::Forward { number, forward });
        None
    }

    /// [`Main::forward_port`] from the palette, which says when it is done.
    pub(super) fn forward_and_tell(&mut self, port: u16) {
        self.forward_port(port, None);
        if let Some(one) = self.details_card.forwards.get_mut(&port) {
            one.tell = true;
        }
    }

    pub fn stop_forwarding(&mut self, port: u16) {
        if let Some(one) = self.details_card.forwards.remove(&port) {
            self.act(Action::Unwatch { number: one.number });
        }
    }

    fn end_forwards(&mut self) {
        let ports: Vec<u16> = self.details_card.forwards.keys().copied().collect();
        for port in ports {
            self.stop_forwarding(port);
        }
    }

    /// The ports of the server whose forwards are being made.
    pub(super) fn forwards_begun(&self) -> Vec<u16> {
        let forwards = self.details_card.forwards.iter();
        let begun = forwards.filter(|(_, one)| one.local.is_none());
        begun.map(|(port, _)| *port).collect()
    }

    /// Each port that is listened on: the server's, and this machine's.
    pub(super) fn forwards_listed(&self) -> Vec<(u16, u16)> {
        let forwards = self.details_card.forwards.iter();
        forwards
            .filter_map(|(port, one)| Some((*port, one.local?)))
            .collect()
    }

    /// This server is put aside: a browser must not open for it later than the press.
    pub(super) fn drop_opens(&mut self) {
        for one in self.details_card.forwards.values_mut() {
            one.then_open = None;
        }
        self.details_card.to_open.clear();
    }

    pub(super) fn forward_seen(&mut self, number: u64, seen: &Seen) {
        let Seen::Said(value) = seen else { return };
        let Some(told) = Told::read(value) else {
            return;
        };
        if self.details_card.probe == Some(number) {
            if let Told::Shares(shares) = told {
                self.details_card.shares = Some(shares);
            }
            return;
        }
        let mut forwards = self.details_card.forwards.iter_mut();
        let Some((port, one)) = forwards.find(|(_, one)| one.number == number) else {
            return;
        };
        let port = *port;
        match told {
            Told::Listening(local) => {
                one.local = Some(local);
                let tell = std::mem::take(&mut one.tell);
                let url = one.then_open.take();
                let url = url.and_then(|url| forwarded_url(local, &url));
                self.details_card.to_open.extend(url);
                if tell {
                    let title = format!("Forwarded port {port}");
                    let words = format!("Apps on this machine reach it at localhost:{local}.");
                    self.notify(Notice::success(title).text(words));
                }
            }
            Told::Failed(why) => {
                let url = one.then_open.take();
                self.stop_forwarding(port);
                // The server turns out to be on this computer: what was to be opened is there.
                if why == Why::SameMachine
                    && let Some(url) = url
                {
                    self.details_card.to_open.push(url);
                    return;
                }
                let words = forward::why(&why, port);
                let title = format!("Could not forward port {port}");
                self.notify(Notice::error(title).text(words));
            }
            Told::Shares(_) => {}
        }
    }

    /// What is to be opened in the system's browser now.
    pub(super) fn take_forwarded_urls(&mut self) -> Vec<String> {
        std::mem::take(&mut self.details_card.to_open)
    }

    /// Stops the server that the process `pid` runs on `port`. It is the server's to check that
    /// this is still so.
    pub fn stop_server(&mut self, pid: u32, port: u16) {
        if self.details_card.stopping.is_some() {
            return;
        }
        self.details_card.stopping = Some((pid, port));
        self.call(browser::stop_local_server(pid, port), |main, answer| {
            main.details_card.stopping = None;
            if let Err(refusal) = answer {
                let why = crate::actions::not_stopped(&refusal);
                main.notify(Notice::error("Could not stop server").text(why));
            }
        });
    }
}

fn collapsed(title: &str) -> String {
    format!("thread-details:collapsed:{title}")
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use talia_native_client::attached::File;
    use talia_native_client::{Action, Event};

    use super::*;
    use crate::app::Server;

    fn main() -> Main {
        let mut main = Main::new(Server::Scripted(Vec::new()));
        main.view.connection = Connection::Connected { failures: 0 };
        main
    }

    fn actions(main: &Main) -> &[Action] {
        let Server::Scripted(actions) = &main.server else {
            panic!("a scripted server");
        };
        actions
    }

    /// Asks for `port` and returns the watch's number.
    fn forward(main: &mut Main, port: u16) -> u64 {
        let url = format!("http://localhost:{port}/");
        assert_eq!(main.forward_port(port, Some(url)), None);
        WATCHES + main.details_card.watches
    }

    fn told(main: &mut Main, number: u64, value: Value) {
        main.forward_seen(number, &Seen::Said(value));
    }

    #[test]
    fn each_press_opens_its_page_and_none_after_the_server_is_put_aside() {
        let mut main = main();
        let first = forward(&mut main, 3000);
        let second = forward(&mut main, 4000);
        told(&mut main, first, json!({"listening": 3000}));
        told(&mut main, second, json!({"listening": 4001}));
        let opened = main.take_forwarded_urls();
        assert_eq!(opened, ["http://localhost:3000/", "http://localhost:4001/"]);

        let late = forward(&mut main, 5000);
        main.drop_opens();
        told(&mut main, late, json!({"listening": 5000}));
        assert!(main.take_forwarded_urls().is_empty());
        assert_eq!(main.forwarded_to(5000), Some(5000));
    }

    #[test]
    fn a_server_that_turns_out_to_be_this_computer_is_opened_as_it_is() {
        let mut main = main();
        let number = forward(&mut main, 3000);
        told(&mut main, number, json!({"failed": "same-machine"}));
        assert_eq!(main.take_forwarded_urls(), ["http://localhost:3000/"]);
        assert!(main.notices_said().is_empty());
        assert!(!main.is_forwarding(3000));
    }

    #[test]
    fn being_signed_out_ends_the_forwards() {
        let mut main = main();
        let number = forward(&mut main, 3000);
        told(&mut main, number, json!({"listening": 3000}));
        main.view.connection = Connection::Blocked {
            reason: "Signed out".into(),
            way_out: WayOut::Pair,
        };
        main.sync_details_card();
        let ended = actions(&main)
            .iter()
            .any(|action| matches!(action, Action::Unwatch { number: of } if *of == number));
        assert!(ended);
        assert_eq!(main.forwarded_to(3000), None);
    }

    #[test]
    fn a_check_that_failed_is_made_again_when_asked() {
        let asks = |main: &Main| {
            let fetches = actions(main).iter().filter_map(|action| match action {
                Action::Fetch { number, .. } => Some(*number),
                _ => None,
            });
            fetches.collect::<Vec<_>>()
        };
        let mut main = main();
        main.ask_what_is_allowed();
        let number = asks(&main)[0];
        let file = Ok(File {
            bytes: b"no".to_vec().into(),
            decoded: None,
        });
        main.heard(Event::Fetched { number, file });
        assert!(main.check_failed());
        main.ask_what_is_allowed();
        assert_eq!(asks(&main).len(), 1, "not without being asked to");
        main.check_again();
        main.ask_what_is_allowed();
        assert_eq!(asks(&main).len(), 2);
    }
}

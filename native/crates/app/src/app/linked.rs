//! A thread of a linked machine this app is not connected to, in a tab: streamed through the
//! shown server and only read (`LinkedThreadPane`). Everything of it is under its machine and
//! thread ([`linked::prefix`]), so it is never taken for a thread here with the same id.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rune::{Latest, ScrollPos, TextEdit, Tx};
use serde_json::Value;
use talia_native_client::earlier::{Earlier, Place};
use talia_native_client::handoff;
use talia_native_client::linked::{self, Dialled, Failure, Offer, Renamed};
use talia_native_client::output::Detail;
use talia_native_client::thread::{Kind, Older, ThreadFold, ThreadView};
use talia_native_client::time::Millis;
use talia_native_client::timeline::{Calls, Folds, Row, meta_last, rows_folded};
use talia_native_client::unloaded::Unloaded;
use talia_native_client::wire::{HistoryPage, ThreadItem};
use talia_native_client::{News, Refusal, Session};

use crate::app::notices::Notice;
use crate::app::one_row::Came;
use crate::app::right::Surface;
use crate::app::{App, Aside, Main, PaneId, Screen, WHOLE};
use crate::group_box::{Top, top_of};
use crate::ssh_view::name_of_way;
use talia_native_client::connection::State as Connection;

#[derive(Default)]
pub struct State {
    /// By prefix. What was read stays when its tab is out of sight.
    read: HashMap<String, Read>,
    /// How often rows were made, for what keeps them.
    revision: u64,
    /// A thread of another machine that a link names, until it is followed.
    pub(super) wanted: Option<(String, String)>,
    /// Moved threads that were followed, and the machines a pairing was tried with by itself.
    followed: HashSet<(String, String)>,
    tried: HashSet<String>,
    /// The moves that are not followed by themselves any more, until their thread is chosen again:
    /// they were followed, or a tab was closed and left the copy here in front.
    gone_to: HashSet<String>,
    /// The offer of a pairing that is answered next had what is not taken.
    pub(super) withheld: bool,
}

/// The rows of a pane and the open ones they were made with.
struct Drawn {
    rows: Vec<Row>,
    open: HashSet<String>,
    /// The first row is in sight, as the list said of these rows.
    top: Option<Top>,
    /// How the reader scrolls it, for the turns before.
    earlier: Earlier,
}

/// How far "Connect to interact" is.
#[derive(Default)]
pub enum Connect {
    #[default]
    Idle,
    Connecting,
    Unreachable(String),
    /// A pairing code of the person's own is needed, for the address where one answered.
    Code {
        label: String,
        host: Option<String>,
    },
    /// The same, as this app does not pair by itself over the way to the shown server.
    Withheld(String),
}

/// The state of a step that is to be asked for once more: no step is in it.
pub(in crate::app) const AGAIN: &str = "again";

/// Has what failed of these steps, and may come now, asked for with the next fold.
pub(in crate::app) fn forget_failed(steps: &mut HashMap<String, (String, Arc<Detail>)>) -> bool {
    let mut any = false;
    for (state, detail) in steps.values_mut() {
        if detail.may_come() && !detail.again {
            AGAIN.clone_into(state);
            any = true;
        }
    }
    any
}

/// Where the stream of one is.
enum Stream {
    No,
    Following(u64),
    /// It failed; a machine that did not answer is asked again at the time.
    Ended {
        again: Option<Millis>,
    },
}

pub struct Read {
    machine: String,
    thread: String,
    label: String,
    /// The title it was opened with, until the thread says its own.
    given: Option<String>,
    own: String,
    fold: ThreadFold,
    /// What was read last, as it is drawn; it stays while the stream is asked again.
    view: Option<ThreadView>,
    renamed: Renamed,
    connect: Connect,
    /// The attempt that runs was not pressed for.
    unasked: bool,
    dialing: Latest<Dialled>,
    /// Its rows in each pane that shows it: what is open differs between them.
    drawn: HashMap<PaneId, Drawn>,
    stream: Stream,
    failure: Option<Failure>,
    /// The stream ended with a failure, and nothing was read since: what steps lack is asked for
    /// again once it goes on, also when "Try again" took the failure away.
    lapsed: bool,
    /// Earlier turns were loaded: after a new start they are loaded again down to this item.
    restore: Option<String>,
    paged: bool,
    /// What opened steps have, by item, with the state of the step it was asked in.
    steps: HashMap<String, (String, Arc<Detail>)>,
}

impl Read {
    fn new(machine: &str, thread: &str, label: &str, given: Option<&str>) -> Self {
        Self {
            machine: machine.to_owned(),
            thread: thread.to_owned(),
            label: label.to_owned(),
            given: given.map(str::to_owned),
            own: String::new(),
            fold: ThreadFold::new(thread),
            view: None,
            renamed: Renamed::default(),
            connect: Connect::Idle,
            unasked: false,
            dialing: Latest::default(),
            drawn: HashMap::new(),
            stream: Stream::No,
            failure: None,
            lapsed: false,
            restore: None,
            paged: false,
            steps: HashMap::new(),
        }
    }

    #[must_use]
    pub fn rows(&self, pane: PaneId) -> &[Row] {
        self.drawn.get(&pane).map_or(&[], |drawn| &drawn.rows)
    }

    #[must_use]
    pub fn connect(&self) -> &Connect {
        &self.connect
    }

    /// The machine and the thread.
    #[must_use]
    pub fn at(&self) -> (&str, &str) {
        (&self.machine, &self.thread)
    }

    /// The machine the thread is on, by name.
    #[must_use]
    pub fn label(&self) -> &str {
        &self.label
    }

    #[must_use]
    pub fn title(&self) -> String {
        linked::title(&self.own, self.given.as_deref(), &self.label)
    }

    #[must_use]
    pub fn view(&self) -> Option<&ThreadView> {
        self.view.as_ref()
    }

    #[must_use]
    pub fn failure(&self) -> Option<&Failure> {
        self.failure.as_ref()
    }

    /// The id the thread's own machine has for a row's item.
    fn bare<'a>(&self, item: &'a str) -> &'a str {
        let prefix = linked::prefix(&self.machine, &self.thread);
        item.strip_prefix(&prefix).unwrap_or(item)
    }

    /// The page that a pane waits for does not come.
    fn forget_asks(&mut self) {
        for drawn in self.drawn.values_mut() {
            drawn.earlier.forget_ask();
        }
    }

    fn redraw(&mut self) {
        let view = self.fold.view();
        if view.loaded {
            let prefix = linked::prefix(&self.machine, &self.thread);
            self.view = Some(linked::renamed(&view, &prefix, &mut self.renamed));
            self.own = self.fold.title().to_owned();
        }
    }
}

impl Main {
    /// Opens the thread `thread` of the linked machine `machine` beside the shown one.
    pub fn open_linked_thread(
        &mut self,
        machine: &str,
        thread: &str,
        label: &str,
        title: Option<&str>,
    ) {
        let title = title.map(str::to_owned).filter(|title| !title.is_empty());
        self.open_surface(Surface::Linked {
            machine: machine.to_owned(),
            thread: thread.to_owned(),
            label: label.to_owned(),
            title,
        });
    }

    #[must_use]
    pub fn linked(&self, machine: &str, thread: &str) -> Option<&Read> {
        self.linked_threads
            .read
            .get(&linked::prefix(machine, thread))
    }

    #[must_use]
    pub fn linked_revision(&self) -> u64 {
        self.linked_threads.revision
    }

    /// What is known of one for a scene that has no server, and why it cannot be read.
    pub(crate) fn hold_linked(
        &mut self,
        machine: &str,
        thread: &str,
        items: Vec<Value>,
        refused: Option<&Refusal>,
    ) {
        let prefix = linked::prefix(machine, thread);
        if self.linked_threads.read.contains_key(&prefix) {
            self.linked_news(&prefix, News::Values(items));
            if let Some(refusal) = refused {
                self.linked_news(&prefix, News::Ended(Some(refusal.clone())));
            }
        }
    }

    /// Follows the linked threads that are on the screen, lets go of the others, and makes their
    /// rows.
    pub(crate) fn refold_linked(&mut self) {
        let shown = self.of_all_panes(|main| match main.surface() {
            Some(Surface::Linked {
                machine,
                thread,
                label,
                title,
            }) => Some((
                main.pane(),
                machine.clone(),
                thread.clone(),
                label.clone(),
                title.clone(),
            )),
            _ => None,
        });
        let shown: Vec<(PaneId, String, String, String, Option<String>)> =
            shown.into_iter().flatten().collect();
        let on: Vec<String> = (shown.iter())
            .map(|(_, machine, thread, ..)| linked::prefix(machine, thread))
            .collect();
        let mut left = Vec::new();
        for (prefix, read) in &mut self.linked_threads.read {
            if !on.contains(prefix) {
                if let Stream::Following(number) = read.stream {
                    left.push(number);
                }
                read.stream = Stream::No;
            }
        }
        for number in left {
            self.unfollow(number);
        }
        for (pane, machine, thread, label, title) in shown {
            let prefix = linked::prefix(&machine, &thread);
            let read = self.linked_threads.read.entry(prefix.clone());
            let read =
                read.or_insert_with(|| Read::new(&machine, &thread, &label, title.as_deref()));
            if matches!(read.stream, Stream::No) {
                self.follow_linked(&prefix);
            }
            self.in_pane(pane, |main| main.linked_rows(&prefix));
            // The page that came shows no row, and the list will not say so again ([`top_of`]).
            if self.is_at_linked_top(pane, &prefix) {
                self.page_linked(&prefix);
                self.in_pane(pane, |main| main.linked_rows(&prefix));
            }
        }
    }

    fn follow_linked(&mut self, prefix: &str) {
        let Some(read) = self.linked_threads.read.get_mut(prefix) else {
            return;
        };
        remember_oldest(read);
        read.fold = ThreadFold::new(read.thread.as_str());
        read.forget_asks();
        let follow = linked::follow(&read.machine, &read.thread);
        let heard = prefix.to_owned();
        let number = self.follow(follow, move |main, news| main.linked_news(&heard, news));
        if let Some(read) = self.linked_threads.read.get_mut(prefix) {
            read.stream = Stream::Following(number);
        }
    }

    fn linked_news(&mut self, prefix: &str, news: News) {
        let via = self.machine_name().to_owned();
        let now = self.time_noted();
        let Some(read) = self.linked_threads.read.get_mut(prefix) else {
            return;
        };
        match news {
            News::Again => {
                remember_oldest(read);
                read.fold = ThreadFold::new(read.thread.as_str());
                read.forget_asks();
            }
            News::Values(values) => {
                let deleted = values.iter().any(|value| {
                    value["kind"] == "event" && value["event"]["type"] == "thread.deleted"
                });
                if !values.is_empty() {
                    read.failure = None;
                    if std::mem::take(&mut read.lapsed) {
                        // The machine answers again.
                        forget_failed(&mut read.steps);
                    }
                }
                if !apply(&mut read.fold, values) {
                    // Something is missing: ask again from the start.
                    if let Stream::Following(number) =
                        std::mem::replace(&mut read.stream, Stream::No)
                    {
                        self.unfollow(number);
                    }
                    self.refold_linked();
                    return;
                }
                read.redraw();
                if deleted {
                    read.failure = Some(linked::gone(&read.label));
                } else if let Some(problem) = read.fold.view().problem
                    && read.view.is_none()
                {
                    let unread = Refusal {
                        tag: String::new(),
                        text: problem,
                    };
                    read.failure = Some(linked::failure(&unread, &via, &read.label));
                }
            }
            News::Ended(refusal) => {
                // A stream that just ends has lost its machine.
                let refusal = refusal.unwrap_or_else(|| Refusal {
                    tag: linked::NOT_READ.to_owned(),
                    text: r#"{"reason":"unreachable"}"#.to_owned(),
                });
                let failure = linked::failure(&refusal, &via, &read.label);
                let again = (failure.unreachable).then_some(now + linked::RETRY_AFTER);
                read.failure = Some(failure);
                read.lapsed = true;
                read.stream = Stream::Ended { again };
            }
        }
        self.restore_linked(prefix);
        self.refold_linked();
    }

    /// "Try again".
    pub fn retry_linked(&mut self, machine: &str, thread: &str) {
        let prefix = linked::prefix(machine, thread);
        if let Some(read) = self.linked_threads.read.get_mut(&prefix) {
            if let Stream::Following(number) = std::mem::replace(&mut read.stream, Stream::No) {
                self.unfollow(number);
            }
            if let Some(read) = self.linked_threads.read.get_mut(&prefix) {
                read.failure = None;
            }
        }
        self.refold_linked();
    }

    /// When a machine that did not answer is asked again.
    pub(crate) fn linked_retry_at(&self) -> Option<Millis> {
        let waiting = self.linked_threads.read.values();
        let waiting = waiting.filter_map(|read| match read.stream {
            Stream::Ended { again } => again,
            _ => None,
        });
        waiting.min()
    }

    /// Asks those whose time has come; true if one did.
    pub(crate) fn linked_retry_due(&mut self, now: Millis) -> bool {
        let mut due = false;
        for read in self.linked_threads.read.values_mut() {
            if matches!(read.stream, Stream::Ended { again: Some(at) } if at <= now) {
                // The failure stays on the screen until something is read.
                read.stream = Stream::No;
                due = true;
            }
        }
        if due {
            self.refold_linked();
        }
        due
    }

    /// The rows of the focused pane. The revision goes up only when they changed: a fold of the
    /// thread of this window leaves them.
    fn linked_rows(&mut self, prefix: &str) {
        let pane = self.pane();
        let Some(read) = self.linked_threads.read.get(prefix) else {
            return;
        };
        let view = read.view.as_ref();
        let folds = Folds::beside(self.device());
        let rows = view.map_or_else(Vec::new, |view| {
            let asking = HashSet::new();
            let mut rows = rows_folded(view, &self.open, false, &asking, Calls::All, folds);
            meta_last(&mut rows, view);
            rows
        });
        let drawn = read.drawn.get(&pane);
        if drawn.is_none_or(|drawn| drawn.rows != rows || drawn.open != self.open) {
            let open = self.open.clone();
            let state = &mut self.linked_threads;
            if let Some(read) = state.read.get_mut(prefix) {
                let before = read.drawn.remove(&pane);
                let (top, earlier) = before
                    .map(|drawn| (drawn.top, drawn.earlier))
                    .unwrap_or_default();
                let drawn = Drawn {
                    rows,
                    open,
                    top,
                    earlier,
                };
                read.drawn.insert(pane, drawn);
                state.revision += 1;
            }
        }
        self.ask_linked_steps(prefix);
    }

    /// A thread of another machine that is only named: read where this server links to it.
    pub(crate) fn open_if_linked(&mut self, machine: String, thread: String) {
        self.call(handoff::linked_names(), move |main, answer| {
            let names = answer
                .map(|answer| handoff::names(&answer))
                .unwrap_or_default();
            match names.iter().find(|(one, _)| *one == machine) {
                Some((_, label)) => main.open_linked_thread(&machine, &thread, label, None),
                None => main.say(
                    None,
                    "Could not open: that machine is not connected.".to_owned(),
                ),
            }
        });
    }

    /// The list of a pane says whether its first row is in sight.
    pub(crate) fn linked_first_in_sight(
        &mut self,
        pane: PaneId,
        (machine, thread): (&str, &str),
        is_in_sight: bool,
    ) -> bool {
        let prefix = linked::prefix(machine, thread);
        let read = self.linked_threads.read.get_mut(&prefix);
        if let Some(drawn) = read.and_then(|read| read.drawn.get_mut(&pane)) {
            drawn.top = is_in_sight.then(|| top_of(drawn.rows.iter()));
            if is_in_sight {
                drawn.earlier.arrived();
            }
        }
        let asks = self.is_at_linked_top(pane, &prefix);
        if asks {
            self.load_older_linked(machine, thread);
        }
        asks
    }

    /// Asks for the turns before when the reader, who scrolls up, comes near to them, as
    /// [`Main::earlier_near`] does. True when it asks.
    pub(crate) fn linked_near(
        &mut self,
        pane: PaneId,
        (machine, thread): (&str, &str),
        at: &ScrollPos,
        by_hand: bool,
        now: Millis,
    ) -> bool {
        let prefix = linked::prefix(machine, thread);
        let more = self.can_page_linked(&prefix);
        let Some(read) = self.linked_threads.read.get_mut(&prefix) else {
            return false;
        };
        let (Some(view), Some(drawn)) = (&read.view, read.drawn.get_mut(&pane)) else {
            return false;
        };
        let first = view.items.first().map_or("", |item| item.id.as_str());
        let place = Place {
            offset: at.offset[1],
            max: at.max[1],
            height: at.viewport[1],
            now,
        };
        let asks = drawn.earlier.scrolled(place, by_hand, first, more);
        if asks {
            // It is on its way at once.
            drawn.earlier.loading();
            self.load_older_linked(machine, thread);
        }
        asks
    }

    /// There is a page before what is shown, and somebody who hears it asked for: while the stream
    /// starts again, what was read stays on the screen and has no cursor.
    fn can_page_linked(&self, prefix: &str) -> bool {
        let connected = matches!(self.view.connection, Connection::Connected { .. });
        connected && { self.linked_threads.read.get(prefix) }.is_some_and(|read| {
            let more = { read.view.as_ref() }.is_some_and(|view| view.older == Older::More);
            more && read.fold.sequence().is_some()
        })
    }

    /// The first row is in sight, and there is a page before it to ask for.
    fn is_at_linked_top(&self, pane: PaneId, prefix: &str) -> bool {
        let Some(read) = self.linked_threads.read.get(prefix) else {
            return false;
        };
        let more = self.can_page_linked(prefix);
        let drawn = read.drawn.get(&pane).filter(|_| more);
        drawn.is_some_and(|drawn| drawn.top.as_ref() == Some(&top_of(drawn.rows.iter())))
    }

    /// The turns before the ones shown.
    pub fn load_older_linked(&mut self, machine: &str, thread: &str) {
        let prefix = linked::prefix(machine, thread);
        self.page_linked(&prefix);
        self.refold_linked();
    }

    fn page_linked(&mut self, prefix: &str) {
        let Some(read) = self.linked_threads.read.get_mut(prefix) else {
            return;
        };
        let Some(cursor) = read.fold.load_older() else {
            return;
        };
        read.redraw();
        let call = linked::history(&read.machine, &read.thread, &cursor);
        let of = prefix.to_owned();
        self.call(call, move |main, answer| {
            let connected = main.is_connected();
            let Some(read) = main.linked_threads.read.get_mut(&of) else {
                return;
            };
            let page = match answer {
                Ok(value) => serde_json::from_value::<HistoryPage>(value).map_err(|error| {
                    Some(Unloaded {
                        why: format!("The answer cannot be read: {error}"),
                        again: true,
                    })
                }),
                // Lost with the connection, as the client does with the threads it has itself.
                Err(refusal) if refusal.is_unreached() && !connected => Err(None),
                Err(refusal) => Err(Some(linked::unloaded(&refusal, "this server", &read.label))),
            };
            match page {
                Ok(page) => {
                    read.paged |= read.fold.add_older(&cursor, page);
                }
                Err(why) => {
                    match why {
                        Some(why) => read.fold.older_failed(why),
                        None => {
                            read.fold.older_lost();
                        }
                    }
                    read.forget_asks();
                    read.restore = None;
                }
            }
            read.redraw();
            main.restore_linked(&of);
            main.refold_linked();
        });
    }

    /// Goes on loading until what was on the screen before a new start is there again.
    fn restore_linked(&mut self, prefix: &str) {
        let Some(read) = self.linked_threads.read.get_mut(prefix) else {
            return;
        };
        if read.fold.sequence().is_none() {
            return;
        }
        let Some(oldest) = &read.restore else {
            return;
        };
        let Some(view) = &read.view else {
            return;
        };
        let there = view.items.iter().any(|item| item.id == *oldest);
        if there || view.older == Older::None {
            read.restore = None;
        } else if view.older == Older::More {
            self.page_linked(prefix);
        }
    }

    /// Asks for what the open rows need and do not have yet, over the link.
    fn ask_linked_steps(&mut self, prefix: &str) {
        let Some(read) = self.linked_threads.read.get(prefix) else {
            return;
        };
        let mut wanted = Vec::new();
        for row in read.rows(self.pane()) {
            let (Row::Item(item) | Row::Member(item)) = row else {
                continue;
            };
            // Nothing is missing of a thought that came whole.
            let opens = matches!(item.kind, Kind::Tool(_) | Kind::Reasoning { cut: true, .. });
            if opens && self.open.contains(&item.id) {
                // Asked once more when the step ends.
                let state = format!("{:?} {:?}", item.status, item.completed);
                let known = read.steps.get(&item.id);
                if known.is_none_or(|(known, _)| *known != state) {
                    wanted.push((item.id.clone(), state));
                }
            }
        }
        for (item, state) in wanted {
            self.ask_linked_step(prefix, item, state, true);
        }
    }

    /// `once_more` as in `Main::ask_side_step`.
    fn ask_linked_step(&mut self, prefix: &str, item: String, state: String, once_more: bool) {
        let Some(read) = self.linked_threads.read.get_mut(prefix) else {
            return;
        };
        let waiting = Detail::asking({ read.steps.get(&item) }.map(|(_, detail)| detail));
        read.steps.insert(item.clone(), (state.clone(), waiting));
        self.linked_threads.revision += 1;
        let call = linked::item(&read.machine, &read.thread, read.bare(&item));
        let of = prefix.to_owned();
        self.call(call, move |main, answer| {
            let lost = once_more && main.lost_before_this_connection(&answer);
            let Some(read) = main.linked_threads.read.get_mut(&of) else {
                return;
            };
            if lost && { read.steps.get(&item) }.is_some_and(|(asked, _)| *asked == state) {
                main.ask_linked_step(&of, item, state, false);
                return;
            }
            if let Some((_, detail)) = read.steps.get_mut(&item) {
                let mut answered = match answer {
                    Ok(answer) => Detail::answered(answer),
                    Err(refusal) => {
                        let why = linked::unloaded(&refusal, "this server", &read.label);
                        Detail::unloaded(why)
                    }
                };
                // Its pictures are on the other machine.
                answered.pictures = 0;
                *detail = Arc::new(answered);
                main.linked_threads.revision += 1;
                main.refold_linked();
            }
        });
    }

    /// "Retry" of an open step. False when the item is of no linked thread.
    pub(in crate::app) fn retry_linked_step(&mut self, item: &str) -> bool {
        let mut read = self.linked_threads.read.iter_mut();
        let Some((_, read)) = read.find(|(prefix, _)| item.starts_with(prefix.as_str())) else {
            return false;
        };
        if let Some((state, detail)) = read.steps.get_mut(item)
            && detail.has_failed()
            && !detail.again
        {
            AGAIN.clone_into(state);
            self.refold_linked();
        }
        true
    }

    /// What an open step of a linked thread has. `None` too when the item is of none.
    pub(in crate::app) fn linked_step(&self, item: &str) -> Option<Arc<Detail>> {
        let mut read = self.linked_threads.read.iter();
        let (_, read) = read.find(|(prefix, _)| item.starts_with(prefix.as_str()))?;
        read.steps.get(item).map(|(_, detail)| Arc::clone(detail))
    }

    /// See [`Main::steps_reconnected`].
    pub(in crate::app) fn linked_steps_reconnected(&mut self) {
        for read in self.linked_threads.read.values_mut() {
            forget_failed(&mut read.steps);
        }
    }

    /// The rows are drawn again: whether there is a connection is not in them.
    pub(in crate::app) fn redraw_linked(&mut self) {
        self.linked_threads.revision += 1;
    }

    /// What a row draws besides what is in it: nothing that can be done with the thread.
    #[must_use]
    pub fn linked_aside(&self, read: &Read, row: &Row) -> Aside {
        let mut aside = Aside::default();
        if let Row::Item(item) = row
            && let Kind::ContextHandoff(line) = &item.kind
        {
            aside.events.ends = self.handoff_ends(line);
        }
        if let Row::Item(item) | Row::Member(item) = row
            && matches!(item.kind, Kind::Tool(_) | Kind::Reasoning { .. })
            && self.open.contains(&item.id)
        {
            aside.details = vec![read.steps.get(&item.id).map(|(_, one)| Arc::clone(one))];
            aside.away = self.is_away();
            aside.whole =
                { self.open.iter() }.any(|key| key.strip_prefix(WHOLE) == Some(item.id.as_str()));
        }
        aside
    }
}

fn remember_oldest(read: &mut Read) {
    if read.paged && read.restore.is_none() {
        read.restore = { read.view.as_ref() }
            .and_then(|view| view.items.first())
            .map(|item| item.id.clone());
    }
    read.paged = false;
}

/// False when the stream has a gap that a new one mends.
fn apply(fold: &mut ThreadFold, values: Vec<Value>) -> bool {
    for value in values {
        let applied = serde_json::from_value::<ThreadItem>(value)
            .map_err(|error| error.to_string())
            .and_then(|item| fold.apply(item).map_err(|gap| gap.0));
        if let Err(reason) = applied {
            if fold.sequence().is_some() {
                return false;
            }
            fold.set_problem(format!("This thread cannot be read: {reason}"));
        }
    }
    true
}

impl App {
    /// "Connect to interact": the shown server is asked for a pairing of this app with the
    /// thread's machine.
    pub fn connect_linked(&mut self, machine: &str, thread: &str) {
        if self.is_switched_off(machine) {
            return self.say_it_is_off(machine);
        }
        self.dial_linked(machine, thread, false);
    }

    /// `unasked` leaves a pairing code to the notice's button and says nothing when it worked.
    fn dial_linked(&mut self, machine: &str, thread: &str, unasked: bool) {
        let (waker, device) = (self.waker.clone(), self.device_key());
        let Some(main) = self.main_mut() else {
            return;
        };
        let prefix = linked::prefix(machine, thread);
        let Some(read) = main.linked_threads.read.get_mut(&prefix) else {
            return;
        };
        if matches!(read.connect, Connect::Connecting) {
            return;
        }
        read.connect = Connect::Connecting;
        read.unasked = unasked;
        if let Some(waker) = waker {
            read.dialing.set_waker(waker);
        }
        let machine = read.machine.clone();
        main.call(linked::pair(&machine), move |main, answer| {
            let withheld = std::mem::take(&mut main.linked_threads.withheld);
            let Some(read) = main.linked_threads.read.get_mut(&prefix) else {
                return;
            };
            // Without one the person can still pair by hand.
            let mut offer = answer.ok().and_then(|answer| Offer::of(&answer));
            if let Some(offer) = &mut offer {
                offer.withheld = withheld;
                read.label.clone_from(&offer.label);
            }
            let machine = read.machine.clone();
            read.dialing.request(offer, move |offer| {
                linked::dial_blocking(offer.as_ref(), &machine, device.as_ref())
            });
        });
    }

    /// "Enter code": the screen that pairs, with the address filled in where one is known. It is
    /// for the machine that has the thread and no other.
    pub(crate) fn pair_by_hand(&mut self, host: Option<&str>, machine: &str, name: &str) {
        self.pair_at(host);
        if let Screen::Pairing(pairing) = &mut self.screen {
            pairing.expected = Some((machine.to_owned(), name.to_owned()));
        }
    }

    /// The screen that pairs with any machine, with the address filled in where one is known.
    pub(super) fn pair_at(&mut self, host: Option<&str>) {
        self.add_machine();
        if let Screen::Pairing(pairing) = &mut self.screen
            && let Some(host) = host
        {
            pairing.link = TextEdit::new(format!("{host}/pair#token="));
        }
    }

    /// Takes what attempts to connect have ended with, of the shown server and of those put
    /// aside, and follows a link to a thread of another machine. True if there was one.
    pub(crate) fn tend_linked(&mut self, tx: &mut Tx) -> bool {
        let followed = self.follow_elsewhere(tx);
        let followed = self.follow_moved(tx) || followed;
        let shown = self.main_mut().and_then(|main| {
            let ended = main.ended_dial()?;
            // Pairing takes a moment: one who has gone elsewhere is not moved.
            let stayed = main.settings_page().is_none()
                && main.page().is_none()
                && matches!(main.surface(), Some(Surface::Linked { machine, thread, .. })
                    if *machine == ended.machine && *thread == ended.thread);
            Some((ended, stayed))
        });
        // One whose server was put aside meanwhile has used its code all the same.
        let ended = shown.or_else(|| {
            let mut aside = self.machines.every_parked();
            aside.find_map(Main::ended_dial).map(|ended| (ended, false))
        });
        let Some((ended, stayed)) = ended else {
            return followed;
        };
        let session = match ended.dialled {
            Dialled::Paired(session) => *session,
            Dialled::Code(host) => {
                if stayed && !ended.unasked {
                    self.pair_by_hand(host.as_deref(), &ended.machine, &ended.label);
                }
                return true;
            }
            // What the thread says of it tells why, before the person enters a code.
            Dialled::Unreachable | Dialled::Withheld => return true,
        };
        let was = self.gives_way(&session, None);
        if let Some(was) = was.filter(|_| !stayed || ended.unasked) {
            // The question would come over what the person does meanwhile.
            if let Some(main) = self.main_mut() {
                let title = format!("Could not connect to {}", ended.label);
                let (saved, asks) = match name_of_way(&was) {
                    Some("SSH") => ("You reach it over SSH", "replace that"),
                    Some(_) => ("You reach it over Talia Connect", "add its address"),
                    None => ("It is saved here with another address", "replace that"),
                };
                let words = format!(
                    "{saved}. \"Connect to interact\" in its thread asks whether to {asks}."
                );
                main.notify(Notice::error(title).text(words));
            }
            return true;
        }
        if stayed
            && let Some(main) = self.main_mut()
            && let Some(tab) = main.surface().map(Surface::id)
        {
            // The thread opens where every thread of a connected machine does.
            main.close_surface(&tab);
        }
        let thread = stayed.then_some(ended.thread.as_str());
        if !self.take_linked(session, thread) {
            return true;
        }
        tx.instant();
        if let Some(main) = self.main_mut() {
            let title = format!("Connected to {}", ended.label);
            let words = "This device is paired with it and can use its threads.";
            main.notify(Notice::success(title).text(words));
        }
        true
    }

    /// `ThreadHandoffFollower`: the open thread that moved is followed to where it goes on. A
    /// machine this app is connected to has it opened there. One it is not paired with is read
    /// through this server, and a pairing is tried once by itself.
    fn follow_moved(&mut self, tx: &mut Tx) -> bool {
        let Some(main) = self.main() else {
            return false;
        };
        // Under a page the conversation is not looked at.
        if main.settings_page().is_some() || main.page().is_some() {
            return false;
        }
        // Another server's tab may be in front already, whose server has the keyboard next.
        let Some(here) = main.thread_row().filter(|_| main.has_focus()) else {
            return false;
        };
        let here = main.thread_ref(&here.id);
        let came = main.take_came();
        let handoff = main.open_handoff().filter(|one| one.state == "departed");
        let Some((id, machine, thread, label)) = handoff.and_then(|one| {
            let thread = one.thread_id.clone()?;
            let id = one.handoff_id.clone();
            Some((id, one.environment_id.clone(), thread, one.label.clone()))
        }) else {
            return false;
        };
        let at = (machine.clone(), thread.clone());
        if let Some(main) = self.main_mut() {
            match came {
                Came::Chosen(chosen) if chosen == here => {
                    main.linked_threads.gone_to.remove(&id);
                }
                // It would bring back the tab that was just closed.
                Came::Closed => {
                    main.linked_threads.gone_to.insert(id);
                    return false;
                }
                Came::Chosen(_) | Came::ByItself => {}
            }
        }
        if self.connected_to(&machine) {
            // Once: switching back to this machine shows the copy that was left here.
            let main = self.main_mut();
            if !main.is_some_and(|main| main.linked_threads.gone_to.insert(id)) {
                return false;
            }
            self.open_there(&machine, tx, |main| main.open_thread(&thread));
            return true;
        }
        let Some(main) = self.main() else {
            return false;
        };
        let state = &main.linked_threads;
        if state.gone_to.contains(&id) || state.followed.contains(&at) || self.paired_with(&machine)
        {
            return false;
        }
        let title = main.thread_row().map(|row| row.title.clone());
        let Some(main) = self.main_mut() else {
            return false;
        };
        main.linked_threads.followed.insert(at);
        let first = main.linked_threads.tried.insert(machine.clone());
        main.open_linked_thread(&machine, &thread, &label, title.as_deref());
        if first {
            self.dial_linked(&machine, &thread, true);
        }
        true
    }

    fn connected_to(&self, machine: &str) -> bool {
        self.server_screen(machine)
            .is_some_and(|there| matches!(there.view.connection, Connection::Connected { .. }))
    }

    /// Keeps the session of a machine that was connected to from a linked thread; `thread` is
    /// opened there. False where the person is asked first, or the machine is switched off.
    pub(super) fn take_linked(&mut self, session: Session, thread: Option<&str>) -> bool {
        // A machine saved with another address keeps it until the person says otherwise.
        if let Some(was) = self.gives_way(&session, None) {
            self.ask_to_replace(was, session);
            return false;
        }
        // Switched off while it was asked for, here or by another running app: what it gave is kept
        // for when it is on.
        self.read_machines();
        if self.goes_off(&session.environment_id) {
            self.save(session);
            return false;
        }
        let shown = self.machines.current.as_ref() == Some(&session.environment_id);
        if thread.is_some() || shown {
            // The screen of the server one comes from goes on running.
            self.park();
            self.take_session(session);
            if let (Some(thread), Some(main)) = (thread, self.main_mut()) {
                main.open_thread(thread);
            }
        } else {
            self.take_session_aside(session.clone());
            self.connect_aside(session);
        }
        true
    }

    /// A link to a thread of another machine: there where this app is connected to it, else read
    /// through the shown server.
    fn follow_elsewhere(&mut self, tx: &mut Tx) -> bool {
        let wanted = self
            .main_mut()
            .and_then(|main| main.linked_threads.wanted.take());
        let Some((machine, thread)) = wanted else {
            return false;
        };
        if self.connected_to(&machine) {
            self.open_there(&machine, tx, |main| main.open_thread(&thread));
            // Its field can take no words, as in `composer::follow`.
            crate::pane_view::pressed_beside(self, tx);
        } else if let Some(main) = self.main_mut() {
            main.open_if_linked(machine, thread);
        }
        true
    }
}

/// An attempt to connect that is over.
struct Ended {
    machine: String,
    thread: String,
    label: String,
    unasked: bool,
    dialled: Dialled,
}

impl Main {
    /// The next attempt of this server's linked threads that is over, with what it shows now.
    fn ended_dial(&mut self) -> Option<Ended> {
        self.linked_threads.read.values_mut().find_map(|read| {
            if !matches!(read.connect, Connect::Connecting) {
                return None;
            }
            let dialled = read.dialing.take()?;
            read.connect = match &dialled {
                Dialled::Paired(_) => Connect::Idle,
                Dialled::Unreachable => Connect::Unreachable(read.label.clone()),
                Dialled::Code(host) => Connect::Code {
                    label: read.label.clone(),
                    host: host.clone(),
                },
                Dialled::Withheld => Connect::Withheld(read.label.clone()),
            };
            Some(Ended {
                machine: read.machine.clone(),
                thread: read.thread.clone(),
                label: read.label.clone(),
                unasked: read.unasked,
                dialled,
            })
        })
    }
}

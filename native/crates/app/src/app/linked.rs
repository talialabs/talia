//! A thread of a linked machine this app is not connected to, in a tab: streamed through the
//! shown server and only read (`LinkedThreadPane`). Everything of it is under its machine and
//! thread ([`linked::prefix`]), so it is never taken for a thread here with the same id.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rune::{Latest, Tx};
use serde_json::Value;
use talia_native_client::handoff;
use talia_native_client::linked::{self, Dialled, Failure, Offer, Renamed};
use talia_native_client::output::Detail;
use talia_native_client::thread::{Kind, Older, ThreadFold, ThreadView};
use talia_native_client::time::Millis;
use talia_native_client::timeline::{Row, rows};
use talia_native_client::wire::{HistoryPage, ThreadItem};
use talia_native_client::{News, Refusal};

use crate::app::notices::Notice;
use crate::app::right::Surface;
use crate::app::{App, Aside, Main, PaneId, WHOLE};

#[derive(Default)]
pub struct State {
    /// By prefix. What was read stays when its tab is out of sight.
    read: HashMap<String, Read>,
    /// How often rows were made, for what keeps them.
    revision: u64,
}

/// The rows of a pane and the open ones they were made with.
struct Drawn {
    rows: Vec<Row>,
    open: HashSet<String>,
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
    dialing: Latest<Dialled>,
    /// Its rows in each pane that shows it: what is open differs between them.
    drawn: HashMap<PaneId, Drawn>,
    stream: Stream,
    failure: Option<Failure>,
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
            dialing: Latest::default(),
            drawn: HashMap::new(),
            stream: Stream::No,
            failure: None,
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
        }
    }

    fn follow_linked(&mut self, prefix: &str) {
        let Some(read) = self.linked_threads.read.get_mut(prefix) else {
            return;
        };
        remember_oldest(read);
        read.fold = ThreadFold::new(read.thread.as_str());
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
            }
            News::Values(values) => {
                let deleted = values.iter().any(|value| {
                    value["kind"] == "event" && value["event"]["type"] == "thread.deleted"
                });
                if !values.is_empty() {
                    read.failure = None;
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
        let rows = view.map_or_else(Vec::new, |view| rows(view, &self.open, false));
        let drawn = read.drawn.get(&pane);
        if drawn.is_none_or(|drawn| drawn.rows != rows || drawn.open != self.open) {
            let open = self.open.clone();
            let state = &mut self.linked_threads;
            if let Some(read) = state.read.get_mut(prefix) {
                read.drawn.insert(pane, Drawn { rows, open });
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
            if let Some((_, label)) = names.iter().find(|(one, _)| *one == machine) {
                main.open_linked_thread(&machine, &thread, label, None);
            }
        });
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
            let Some(read) = main.linked_threads.read.get_mut(&of) else {
                return;
            };
            let page = answer
                .ok()
                .and_then(|value| serde_json::from_value::<HistoryPage>(value).ok());
            match page {
                Some(page) => {
                    read.paged |= read.fold.add_older(&cursor, page);
                }
                None => {
                    read.fold.older_failed();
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
            if matches!(item.kind, Kind::Tool(_)) && self.open.contains(&item.id) {
                // Asked once more when the step ends.
                let state = format!("{:?} {:?}", item.status, item.completed);
                let known = read.steps.get(&item.id);
                if known.is_none_or(|(known, _)| *known != state) {
                    wanted.push((item.id.clone(), state));
                }
            }
        }
        for (item, state) in wanted {
            self.ask_linked_step(prefix, item, state);
        }
    }

    fn ask_linked_step(&mut self, prefix: &str, item: String, state: String) {
        let Some(read) = self.linked_threads.read.get_mut(prefix) else {
            return;
        };
        let before = { read.steps.get(&item) }.map(|(_, detail)| Arc::clone(detail));
        let waiting = before.unwrap_or_else(|| Arc::new(Detail::loading()));
        read.steps.insert(item.clone(), (state, waiting));
        self.linked_threads.revision += 1;
        let call = linked::item(&read.machine, &read.thread, read.bare(&item));
        let of = prefix.to_owned();
        self.call(call, move |main, answer| {
            let Some(read) = main.linked_threads.read.get_mut(&of) else {
                return;
            };
            if let Some((_, detail)) = read.steps.get_mut(&item) {
                let mut answered = match answer {
                    Ok(answer) => Detail::answered(answer),
                    Err(refusal) => {
                        Detail::failed(linked::failure(&refusal, "this server", &read.label).title)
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

    /// What a row draws besides what is in it: nothing that can be done with the thread.
    #[must_use]
    pub fn linked_aside(&self, read: &Read, row: &Row) -> Aside {
        let mut aside = Aside::default();
        if let Row::Item(item) | Row::Member(item) = row
            && matches!(item.kind, Kind::Tool(_))
            && self.open.contains(&item.id)
        {
            aside.details = vec![read.steps.get(&item.id).map(|(_, one)| Arc::clone(one))];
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
        let waker = self.waker.clone();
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
        if let Some(waker) = waker {
            read.dialing.set_waker(waker);
        }
        let machine = read.machine.clone();
        main.call(linked::pair(&machine), move |main, answer| {
            let Some(read) = main.linked_threads.read.get_mut(&prefix) else {
                return;
            };
            let offer = answer.ok().and_then(|answer| Offer::of(&answer));
            match offer {
                // Without one the user can still pair by hand.
                None => {
                    read.connect = Connect::Code {
                        label: read.label.clone(),
                        host: None,
                    };
                }
                Some(offer) if offer.urls.is_empty() => {
                    read.connect = match offer.credential {
                        Some(_) => Connect::Unreachable(offer.label),
                        None => Connect::Code {
                            label: offer.label,
                            host: None,
                        },
                    };
                }
                Some(offer) => {
                    read.label = offer.label.clone();
                    let machine = read.machine.clone();
                    read.dialing
                        .request(offer, move |offer| linked::dial_blocking(&offer, &machine));
                }
            }
        });
    }

    /// Takes what an attempt to connect has ended with; true if one has.
    pub(crate) fn tend_linked(&mut self, tx: &mut Tx) -> bool {
        let Some(main) = self.main_mut() else {
            return false;
        };
        let ended = main.linked_threads.read.values_mut().find_map(|read| {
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
            };
            Some((
                read.machine.clone(),
                read.thread.clone(),
                read.label.clone(),
                dialled,
            ))
        });
        let Some((machine, thread, label, dialled)) = ended else {
            return false;
        };
        let Dialled::Paired(session) = dialled else {
            return true;
        };
        // Pairing takes a moment: one who has gone elsewhere is not moved.
        let stayed = matches!(
            main.surface(),
            Some(Surface::Linked { machine: at, thread: of, .. }) if *at == machine && *of == thread
        );
        if stayed {
            // The thread opens where every thread of a connected machine does.
            main.close_surface(&format!("linked:{machine}/{thread}"));
            self.take_session(*session);
            if let Some(main) = self.main_mut() {
                main.open_thread(&thread);
            }
        } else {
            self.take_session_aside(*session);
        }
        tx.instant();
        if let Some(main) = self.main_mut() {
            let title = format!("Connected to {label}");
            let words = "This device is paired with it and can use its threads.";
            main.notify(Notice::success(title).text(words));
        }
        true
    }
}

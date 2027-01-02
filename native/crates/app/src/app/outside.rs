//! Opening from outside: what a start of the app was given, by itself or by a second start that
//! handed over, and what becomes of it once the server has said what there is. Only one app runs.
//!
//! What may be opened at all is decided in [`talia_native_client::outside`]. What the person
//! named comes in through [`App::open_from_outside`]; what anyone may have written through
//! [`App::open_link`], which asks before it does more than show what is here already. `talia app`
//! asks over a socket of its own ([`App::open_workspace`]) and waits to hear what became of it.

use std::collections::{HashMap, VecDeque};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rune::{AppHandle, TextEdit, Tx, WakeKey};
use serde_json::json;
use talia_native_client::composer_tokens;
use talia_native_client::connection::State as Connection;
use talia_native_client::outside::control::{self, Answer, Code};
use talia_native_client::outside::link::{NewThread, Prompt, PullLink, choice, host_of};
#[cfg(unix)]
use talia_native_client::outside::socket::{self, Claim, Primary};
use talia_native_client::outside::{self, Arguments, Link, Request, Target, ThreadLink};
use talia_native_client::starts;
use talia_native_client::time::Millis;
use talia_native_client::updater::{swap, versions};
use talia_native_client::{Call, Machine, Refusal, Store};

use super::alerts::Told;
use super::notices::Notice;
use super::right::Surface;
use super::updater::{self, Installed};
use super::{App, Main, Phase, Screen};

mod pull;
mod web;

const WAKE: WakeKey = WakeKey::new(69);
/// The wake-up that ends the half second after a link moved the window.
const MOVED: WakeKey = WakeKey::new(171);
/// The wake-up that ends the half second after a question came.
const ASKED: WakeKey = WakeKey::new(172);
/// How long a target waits for a server that is there, and a page for its folder to be listed.
const PATIENCE: Millis = 30_000;
/// How long `talia app` waits for a server: less than it is given to be answered at all.
const COMMAND_PATIENCE: Millis = 12_000;
/// How many targets wait at once.
const MOST: usize = 8;
/// How long after a link put something under the person's hands a press is not taken: one that was
/// under way is not a press on what the link brought.
const READING: Millis = 500;
/// What a question says after another link arrived.
const LEFT_OUT: &str = " Another link arrived: answer this, then open that one again.";
/// How much of an address a question shows.
const SHOWN: usize = 300;
const NOT_HERE: &str = "The app does not find the data of the server shown on this computer, \
                        so it cannot give it this computer's files.";
const TOO_MUCH: &str = "The app has too much waiting to be opened already.";
const NOT_CONNECTED: &str = "The desktop app's primary local environment is not connected.";
const NOT_ADDED: &str = "Failed to add project";
const NO_THREAD: &str = "talia could not open a new thread for the project.";
/// What `talia app` is told where the window has to ask the person first.
const ASKS: &str = "The app asks in its window first: something written there is not saved.";

/// What was asked for and is not opened yet, the oldest first. It outlives a change of the server
/// shown.
#[derive(Default)]
pub struct Waiting {
    queue: VecDeque<Pending>,
    /// The screen of this start is there, after the session of the last time was read.
    resumed: bool,
    /// A pairing link that came before that: the screen it would fill may be replaced.
    pairing: Option<String>,
    /// Set when the app begins to quit, for the thread that takes requests.
    quitting: Option<Arc<AtomicBool>>,
    /// Where `talia app` asks, while this app listens there.
    #[cfg(unix)]
    control: Option<Arc<control::Socket>>,
}

impl Waiting {
    pub(super) fn leaving(&self) {
        if let Some(quitting) = &self.quitting {
            quitting.store(true, Ordering::SeqCst);
        }
        #[cfg(unix)]
        if let Some(control) = &self.control {
            control.close();
        }
    }
}

enum What {
    /// The person named it: a path, or a link to a thread.
    Named(String),
    /// A folder dropped on the list: it is named where it fails.
    Dropped(String),
    /// A link anyone may have written. `agreed`: the person said yes to the server it needs.
    Link { url: String, agreed: bool },
    /// The `talia app` command named a folder.
    Command {
        root: String,
        platform: &'static str,
        answer: Answer,
    },
}

impl What {
    fn could_not(&self) -> String {
        let noun = match self {
            Self::Named(target) => Target::noun(target),
            Self::Dropped(path) => {
                let name = Path::new(path).file_name();
                let name = name.map_or(path.as_str().into(), OsStr::to_string_lossy);
                return format!("Could not add \"{name}\"");
            }
            Self::Link { .. } => "link",
            Self::Command { .. } => "folder",
        };
        format!("Could not open the {noun}")
    }
}

struct Pending {
    what: What,
    /// None while there is no server: no time counts then.
    until: Option<Millis>,
    /// The server that was switched to for it, and every server it was tried with.
    switching: Option<String>,
    tried: Vec<String>,
}

#[derive(Default)]
pub struct State {
    /// What is opened once the list has its project.
    awaited: Option<Awaited>,
    /// A call whose answer opens something is under way.
    calling: bool,
    /// A linked thread that is not in the list and is there, with the link's prompt. It is opened
    /// from the tick: an answer runs in the pane that asked, whatever pane has the thread.
    found: Option<(String, Option<Linked>)>,
    /// The time of the last wake-up, for what a press on a message of a link stamps.
    now: Millis,
    /// The message that asks about a link, while it stands.
    question: Option<u64>,
    /// The shown server's machine, when there are others to mistake it for.
    whose: Option<String>,
    /// A link whose other server the person agreed to.
    agreed: Option<Again>,
    /// What links wrote into message fields that the person has not touched since, by thread.
    unread: HashMap<String, String>,
    /// A link has just moved the window.
    moved: Moment,
    /// A question has just come to the front.
    asked: Moment,
}

/// The half second after something came under the person's hands.
#[derive(Default)]
struct Moment {
    new: bool,
    until: Option<Millis>,
}

impl Moment {
    fn start(&mut self) {
        self.new = true;
    }

    fn running(&self) -> bool {
        self.new || self.until.is_some()
    }

    /// Counts it down. True when it has only now begun.
    fn tick(&mut self, now: Millis, tx: &mut Tx, wake: WakeKey) -> bool {
        let begun = std::mem::take(&mut self.new);
        if begun {
            self.until = Some(now.saturating_add(READING));
        }
        match self.until {
            Some(until) if now < until => tx.wake_at_unix_key(wake, until),
            _ => self.until = None,
        }
        begun
    }
}

struct Awaited {
    project: String,
    then: Then,
    until: Option<Millis>,
}

/// What goes on once the person has said to leave Settings.
enum Again {
    Open(What),
    Pair(String),
    Told(Told),
    ByHand(ByHand),
}

/// A press that leaves for the pairing screen.
pub(super) enum ByHand {
    /// "Add environment", with the address to fill in.
    Add(Option<String>),
    /// "Add route" of this saved server.
    Route(String),
    /// "Pair again" of a saved server, for the way at this address if one was meant.
    Machine(String, Option<String>),
}

enum Then {
    /// A new thread, and its ids for whoever asked with `talia app`.
    Thread(Option<Answer>),
    Show(Page),
    Prompt(Linked),
    /// A new thread in which an agent imports from T3 Code.
    AppImport,
}

/// What the thread's browser is to show.
enum Page {
    File(String),
    Address(String),
}

/// A prompt of a link, with the model the link asks for.
#[derive(Clone)]
struct Linked {
    prompt: Prompt,
    provider: Option<String>,
    model: Option<String>,
}

impl Linked {
    /// Whoever wrote the link wrote these words: none of them becomes a chip.
    fn defuse(&mut self) {
        self.prompt.text = composer_tokens::defused(&self.prompt.text);
    }

    /// A prompt of a link that asks for no model.
    fn of(prompt: Prompt) -> Self {
        Self {
            prompt,
            provider: None,
            model: None,
        }
    }
}

impl App {
    /// Opens what the person named, on the command line or with "Open with", after what was asked
    /// for before.
    ///
    /// # Errors
    /// When too much waits already.
    pub fn open_from_outside(&mut self, target: String, tx: &mut Tx) -> Result<(), String> {
        // Only a link to a thread is followed as it is; every other link is asked about.
        if outside::is_link(&target) && outside::thread_link(&target, &self.origins()).is_none() {
            return self.open_link(target, tx);
        }
        self.await_outside(What::Named(target), tx)
    }

    /// Opens a link the system passed, which anyone may have written. It never names a file, and
    /// by itself it only shows: a thread, a new thread, a filled field.
    ///
    /// # Errors
    /// When it cannot be taken.
    pub fn open_link(&mut self, url: String, tx: &mut Tx) -> Result<(), String> {
        // Needs no server, so it does not wait for one.
        if let Ok(Link::Pairing { text, .. }) = outside::link(&url, &[]) {
            if !self.outside.resumed {
                self.outside.pairing = Some(text);
                return Ok(());
            }
            return self.fill_pairing(&text);
        }
        self.await_outside(What::Link { url, agreed: false }, tx)
    }

    /// Opens the folder `talia app` asked for, as one the person named, and tells the command what
    /// became of it.
    pub fn open_workspace(&mut self, request: control::Request, answer: Answer, tx: &mut Tx) {
        let what = What::Command {
            root: request.workspace_root,
            platform: request.platform,
            answer,
        };
        if self.outside.queue.len() >= MOST {
            if let What::Command { answer, .. } = what {
                answer.refuse(Code::InternalError, TOO_MUCH);
            }
            return;
        }
        // Never refused: there is room.
        drop(self.await_outside(what, tx));
    }

    fn open_request(&mut self, request: Request, tx: &mut Tx) -> Result<(), String> {
        for target in request.targets {
            self.open_from_outside(target, tx)?;
        }
        match request.link {
            Some(link) => self.open_link(link, tx),
            None => Ok(()),
        }
    }

    fn await_outside(&mut self, what: What, tx: &mut Tx) -> Result<(), String> {
        if self.outside.queue.len() >= MOST {
            return Err(TOO_MUCH.to_owned());
        }
        self.queue_outside(what, tx);
        Ok(())
    }

    /// A folder dropped on the list. However many were dropped together, each is taken.
    pub(crate) fn open_dropped_folder(&mut self, path: String, tx: &mut Tx) {
        self.queue_outside(What::Dropped(path), tx);
    }

    fn queue_outside(&mut self, what: What, tx: &mut Tx) {
        self.outside.queue.push_back(Pending {
            what,
            until: None,
            switching: None,
            tried: Vec::new(),
        });
        let now = self.time();
        tick(self, now, tx);
    }

    /// How many targets are not opened yet.
    #[must_use]
    pub fn outside_waiting(&self) -> usize {
        self.outside.queue.len()
    }

    /// The screen of the start is there: a pairing link that came before it can fill it.
    pub(super) fn outside_resumed(&mut self) {
        self.outside.resumed = true;
        if let Some(link) = self.outside.pairing.take() {
            // Why it could not is on the screen then.
            drop(self.fill_pairing(&link));
        }
    }

    /// Whether a link wrote the pairing screen's field just now.
    pub(super) fn just_filled(&self) -> bool {
        let Screen::Pairing(form) = &self.screen else {
            return false;
        };
        let now = self.time();
        form.filled
            .as_ref()
            .is_some_and(|(_, at)| (0..READING).contains(&(now - at)))
    }

    /// The pairing screen with the link in its field. The person presses Connect.
    fn fill_pairing(&mut self, link: &str) -> Result<(), String> {
        if let Screen::Main(main) = &mut self.screen {
            // The screen of the start puts the server aside, which drops some of Settings' forms.
            if main.being_written_anywhere().is_some() {
                main.ask_to_go("to pair a server", Again::Pair(link.to_owned()));
                return Ok(());
            }
            self.add_machine();
        }
        let now = self.time();
        let Screen::Pairing(form) = &mut self.screen else {
            return Ok(());
        };
        let busy = matches!(
            form.phase,
            Phase::Asking | Phase::Opening | Phase::Starting(_) | Phase::Replace { .. }
        );
        // Nothing is written over what the person typed.
        if busy || !form.link.text.trim().is_empty() {
            let why = "A link to pair with a server arrived while the screen was in use.";
            self.machines.said = Some(why.to_owned());
            return Err(why.to_owned());
        }
        if matches!(form.phase, Phase::Refused(_)) {
            form.phase = Phase::Editing;
        }
        form.link = TextEdit::new(link);
        form.filled = Some((link.to_owned(), now));
        Ok(())
    }

    /// The addresses of the paired servers, also where the account has them, and of the one shown.
    fn origins(&self) -> Vec<String> {
        let machines = self.store.machines();
        let of_account = { machines.iter() }
            .filter_map(|one| self.connect.origin_of(&one.environment_id))
            .map(str::to_owned);
        let of_account: Vec<_> = of_account.collect();
        let mut origins: Vec<String> = machines.into_iter().map(|one| one.origin).collect();
        origins.extend(of_account);
        let shown = self.main().map(|main| main.origin.clone());
        origins.extend(shown.filter(|origin| !origin.is_empty()));
        origins
    }

    fn open_target(&mut self, mut pending: Pending, tx: &mut Tx) {
        let machines = self.store.machines();
        let current = self.machines.current.clone();
        let origins = self.origins();
        let several = self.several_servers() || machines.len() > 1;
        let Some(main) = self.main_mut() else { return };
        // With several servers a question says which machine it is about.
        main.outside.whose = several.then(|| main.machine_name().to_owned());
        let title = pending.what.could_not();
        // The server to show first, if the one shown cannot open it.
        let (opening, other) = match &pending.what {
            What::Named(named) | What::Dropped(named) => match outside::target(named, &origins) {
                Ok(Target::Thread(link)) => {
                    let other = other_server(&link, current.as_deref());
                    (Opening::Thread(link, None), other)
                }
                Ok(target) if !main.has_these_files() => {
                    let next = next_here(&machines, current.as_deref(), &pending.tried);
                    let Some(next) = next else {
                        main.notify(Notice::error(title).text(NOT_HERE));
                        return;
                    };
                    (Opening::of(target), Some(next))
                }
                Ok(target) => (Opening::of(target), None),
                Err(why) => {
                    main.notify(Notice::error(title).text(why));
                    return;
                }
            },
            What::Link { url, agreed } => match outside::link(url, &origins) {
                Ok(Link::Thread { thread, prompt }) => {
                    let other = other_server(&thread, current.as_deref());
                    // Another server is shown only on the person's word.
                    let unasked = other.as_ref().filter(|_| !agreed);
                    let paired = unasked.and_then(|other| {
                        { machines.iter() }.find(|one| one.environment_id == *other)
                    });
                    if let Some(machine) = paired {
                        main.ask_switch(url.clone(), &machine.label, &machine.origin);
                        return;
                    }
                    (Opening::Thread(thread, prompt), other)
                }
                Ok(Link::New(new)) => (Opening::New(new), None),
                Ok(Link::Pull(pull)) => (Opening::Pull(pull), None),
                Ok(Link::Web(address)) => (Opening::Web(address), None),
                Ok(Link::Pairing { .. }) => return,
                Err(why) => {
                    main.notify(Notice::error(title).text(why));
                    return;
                }
            },
            What::Command { .. } if main.has_these_files() => (Opening::Command, None),
            What::Command { .. } => {
                let next = next_here(&machines, current.as_deref(), &pending.tried);
                let Some(next) = next else {
                    main.notify(Notice::error(title).text(NOT_HERE));
                    pending.refuse(Code::EnvironmentUnavailable, NOT_CONNECTED);
                    return;
                };
                (Opening::Command, Some(next))
            }
        };
        if let Some(other) = other {
            if !{ machines.iter() }.any(|machine| machine.environment_id == other) {
                let why = "This thread is on a server this app is not paired with.";
                main.notify(Notice::error(title).text(why));
                return;
            }
            // A switch drops some of Settings' forms. A link that was agreed to was asked about.
            let asked = matches!(pending.what, What::Link { agreed: true, .. });
            if !asked && main.being_written_anywhere().is_some() {
                let what = match pending.what {
                    What::Command { root, answer, .. } => {
                        answer.refuse(Code::ThreadOpenFailed, ASKS);
                        What::Named(root)
                    }
                    what => what,
                };
                main.ask_to_go("to open it", Again::Open(what));
                return;
            }
            pending.tried.extend(current);
            pending.tried.push(other.clone());
            pending.switching = Some(other.clone());
            pending.until = None;
            self.outside.queue.push_front(pending);
            self.go_to_machine(&other, tx);
            tx.wake_at_unix_key(WAKE, self.time());
            return;
        }
        match opening {
            Opening::Folder(path) => {
                let dropped = matches!(pending.what, What::Dropped(_));
                let failed = if dropped { title } else { NOT_ADDED.to_owned() };
                main.open_folder_from_outside(&path, failed, None);
            }
            Opening::Command => {
                if let What::Command {
                    root,
                    platform,
                    answer,
                } = pending.what
                {
                    main.open_for_command(&root, platform, answer);
                }
            }
            Opening::File(path) => main.open_in_browser(Page::File(path)),
            Opening::Thread(link, prompt) => main.open_linked(&link, prompt),
            Opening::New(new) => main.open_new(new),
            Opening::Pull(pull) => main.open_pull_link(pull),
            Opening::Web(address) => main.open_web_link(address),
        }
    }
}

/// What one of them comes to on the server that is shown.
enum Opening {
    Folder(String),
    /// The folder of [`What::Command`].
    Command,
    File(String),
    Thread(ThreadLink, Option<Prompt>),
    New(NewThread),
    Pull(PullLink),
    Web(String),
}

impl Opening {
    fn of(target: Target) -> Self {
        match target {
            Target::Folder(path) => Self::Folder(path),
            Target::Page(path) => Self::File(path),
            Target::Thread(link) => Self::Thread(link, None),
        }
    }
}

impl Pending {
    /// Whether nobody waits for it any more: the command was answered or went away.
    fn gone(&self) -> bool {
        matches!(&self.what, What::Command { answer, .. } if answer.gone())
    }

    /// Tells the command, if one asked, why nothing came of it.
    fn refuse(self, code: Code, why: &str) {
        if let What::Command { answer, .. } = self.what {
            answer.refuse(code, why);
        }
    }
}

/// A paired server of this machine that was not tried: it takes what the one shown cannot.
fn next_here(machines: &[Machine], current: Option<&str>, tried: &[String]) -> Option<String> {
    let mut all = machines.iter();
    let next = all.find(|machine| {
        current != Some(machine.environment_id.as_str())
            && !tried.contains(&machine.environment_id)
            && outside::on_this_machine(&machine.origin)
    });
    next.map(|machine| machine.environment_id.clone())
}

/// The server a thread link needs, if it is not the one shown.
fn other_server(link: &ThreadLink, current: Option<&str>) -> Option<String> {
    let named = link.environment.clone();
    named.filter(|named| current != Some(named.as_str()))
}

/// Opens what waits, once it can be. True when something changed.
pub(super) fn tick(app: &mut App, now: Millis, tx: &mut Tx) -> bool {
    let changed = open_waiting(app, now, tx);
    // The keyboard does not stay where a link brought something else: what was being typed is
    // not typed into it, and a Return on its way does not send it.
    if let Some(main) = app.main_mut() {
        main.outside.now = now;
        if main.outside.moved.tick(now, tx, MOVED) {
            tx.blur();
        }
        main.outside.asked.tick(now, tx, ASKED);
    }
    // A question of a server without the keyboard can be answered where it stands.
    for (_, main) in app.machines.parked_mut() {
        main.outside.now = now;
        main.outside.asked.tick(now, tx, ASKED);
    }
    changed
}

fn open_waiting(app: &mut App, now: Millis, tx: &mut Tx) -> bool {
    // The question is answered on any server on the window, with the keyboard or without it.
    let agreed = app.main_mut().and_then(|main| main.outside.agreed.take());
    let agreed = agreed.or_else(|| {
        let mut parked = app.machines.parked_mut();
        parked.find_map(|(_, main)| main.outside.agreed.take())
    });
    match agreed {
        Some(Again::Open(what)) => app.outside.queue.push_front(Pending {
            what,
            until: None,
            switching: None,
            tried: Vec::new(),
        }),
        // Why it could not is on the screen then.
        Some(Again::Pair(link)) => drop(app.fill_pairing(&link)),
        Some(Again::Told(of)) => super::alerts::clicked(app, &of, tx),
        Some(Again::ByHand(ByHand::Add(host))) => app.add_environment(host.as_deref()),
        Some(Again::ByHand(ByHand::Route(id))) => app.add_route(&id),
        Some(Again::ByHand(ByHand::Machine(id, way))) => {
            app.pair_way_again(&id, way.as_deref(), tx);
        }
        None => {}
    }
    // What the command no longer waits for is not opened later.
    app.outside.queue.retain(|pending| !pending.gone());
    let (mut changed, mut awaited_due) = app
        .main_mut()
        .map_or((false, None), |main| main.awaited_tick(now));
    if let Some(main) = app.main_mut() {
        changed |= main.open_found();
    }
    // What is opened on a server that has lost the keyboard since comes up there, and takes it.
    let mut listed = None;
    for (server, main) in app.machines.parked_mut() {
        if main.awaited_is_listed() || main.outside.found.is_some() {
            listed = Some(server.to_owned());
            continue;
        }
        let (done, due) = main.awaited_tick(now);
        changed |= done;
        awaited_due = awaited_due.into_iter().chain(due).min();
    }
    if let Some(server) = listed {
        app.open_there(&server, tx, |main| {
            main.open_awaited();
            main.open_found();
        });
        changed = true;
    }
    let wake = |tx: &mut Tx, due: Option<Millis>| {
        if let Some(due) = due.into_iter().chain(awaited_due).min() {
            tx.wake_at_unix_key(WAKE, due);
        }
    };
    let shown = app.main().map(|main| {
        let current = app.machines.current.clone();
        (main.ready_for_outside(), main.busy_from_outside(), current)
    });
    let Some(pending) = app.outside.queue.front_mut() else {
        wake(tx, None);
        return changed;
    };
    // No time counts while there is no server, but for the command, which waits to hear.
    if shown.is_none() && !matches!(pending.what, What::Command { .. }) {
        pending.until = None;
        return changed;
    }
    let (ready, busy, current) = shown.unwrap_or_default();
    let patience = match pending.what {
        What::Command { .. } => COMMAND_PATIENCE,
        _ => PATIENCE,
    };
    let until = *pending
        .until
        .get_or_insert_with(|| now.saturating_add(patience));
    let arrived = pending.switching.is_none() || pending.switching == current;
    let late = now >= until;
    // One at a time, so that what was asked for last is what shows.
    if !late && !(ready && arrived && !busy) {
        wake(tx, Some(until));
        return changed;
    }
    let Some(pending) = app.outside.queue.pop_front() else {
        return changed;
    };
    if ready && arrived {
        app.open_target(pending, tx);
        changed = true;
    } else {
        let machines = app.store.machines();
        let gone = pending.switching.as_ref().is_some_and(|wanted| {
            !{ machines.iter() }.any(|machine| machine.environment_id == *wanted)
        });
        let why = if gone {
            "The app is not paired with that server any more."
        } else {
            "The server did not answer."
        };
        if let Some(main) = app.main_mut() {
            let title = pending.what.could_not();
            main.notify(Notice::error(title).text(why));
            changed = true;
        }
        pending.refuse(Code::EnvironmentUnavailable, NOT_CONNECTED);
    }
    wake(tx, (!app.outside.queue.is_empty()).then_some(now));
    changed
}

impl Main {
    fn ready_for_outside(&self) -> bool {
        matches!(self.view.connection, Connection::Connected { .. })
            && self.view.shell.loaded
            && !self.server_config().value().is_null()
    }

    /// Whether a link has just moved the window: what the person does now was meant for what
    /// was there before.
    pub(crate) fn just_moved(&self) -> bool {
        self.outside.moved.running()
    }

    /// Whether this message asks about a link and has only just come: a press that was under way
    /// is not one on its button.
    pub(super) fn just_asked(&self, id: u64) -> bool {
        self.outside.question == Some(id) && self.outside.asked.running()
    }

    /// Whether the message field holds what a link wrote and the person has not touched since.
    /// Return does not send that.
    #[must_use]
    pub(crate) fn holds_linked(&self) -> bool {
        if self.editing_queued().is_some() {
            return false;
        }
        let words = self.thread_id().and_then(|id| self.outside.unread.get(id));
        words.is_some_and(|words| self.draft_words().contains(words.as_str()))
    }

    /// The person pressed in the message field or wrote in it: what stands there is theirs.
    pub(crate) fn touched_field(&mut self) {
        if self.editing_queued().is_some() {
            return;
        }
        if let Some(thread) = self.thread_id().map(str::to_owned) {
            self.outside.unread.remove(&thread);
        }
    }

    /// The thread's message went on a press of its button.
    pub(super) fn linked_sent(&mut self, thread: &str) {
        self.outside.unread.remove(thread);
    }

    /// Whether these words of the thread are a link's that the person never touched. They are not
    /// kept for the next start, which would not know where they came from.
    pub(super) fn is_unread_link(&self, thread: &str, words: &str) -> bool {
        self.outside
            .unread
            .get(thread)
            .is_some_and(|one| one == words)
    }

    fn busy_from_outside(&self) -> bool {
        self.outside.calling || self.outside.awaited.is_some() || self.places.added.is_some()
    }

    /// Whether the server shown has this machine's files, so that a path here is a path there.
    pub(crate) fn has_these_files(&self) -> bool {
        outside::data_is_here(self.server_config().value())
    }

    /// Asks before a link does something.
    fn ask_first(
        &mut self,
        title: impl Into<String>,
        words: String,
        yes: &str,
        then: impl FnOnce(&mut Main, &mut Tx) + 'static,
    ) {
        let notice = Notice::warning(title).text(words).action_tx(yes, then);
        self.ask_question(notice.action_goes().stays());
    }

    /// Puts a question of a link to the person. One stands at a time, so that no other takes the
    /// place of its buttons: false where this one was not taken.
    fn ask_question(&mut self, question: Notice) -> bool {
        self.outside.asked.start();
        // The one that stands comes to the front again and says that the other was not taken.
        let standing = self.outside.question.take();
        if let Some(mut asked) = standing.and_then(|id| self.notices.stack.remove(id)) {
            let said = asked.text.get_or_insert_default();
            if !said.ends_with(LEFT_OUT) {
                said.push_str(LEFT_OUT);
            }
            self.outside.question = Some(self.notify(asked));
            return false;
        }
        self.outside.question = Some(self.notify(question));
        true
    }

    /// Where something is being written that going elsewhere would lose. The one rule for every
    /// way in from outside.
    fn being_written(&self) -> Option<&'static str> {
        if self.writing_in_settings() {
            return Some("Settings");
        }
        // The one of the project's settings page goes with that page.
        if self.action_form.as_ref().is_some_and(|form| !form.on_page) {
            return Some("the project action");
        }
        if self.writes_a_commit() {
            return Some("the commit dialog");
        }
        if self.adds_a_secret() {
            return Some("the new secret");
        }
        // From a terminal's pane a thread is opened in that of its conversation.
        let talk = self.other_talk();
        let there = || talk.and_then(|pane| self.with_pane(pane, Main::typed_in_card)?);
        self.typed_in_card().or_else(there)
    }

    /// The same before the shown server is left, which wipes the cards of every pane.
    pub(super) fn being_written_anywhere(&self) -> Option<&'static str> {
        let cards = || self.of_panes(Main::typed_in_card).into_iter().flatten();
        self.being_written().or_else(|| cards().next())
    }

    /// What is typed into a card of the thread or its browser: another thread in the pane wipes
    /// it.
    fn typed_in_card(&self) -> Option<&'static str> {
        if self.signs_in() {
            return Some("the page's sign-in");
        }
        if self.answers_page() {
            return Some("the page's question");
        }
        if self.link_cards.typed() {
            return Some("the environment dialog");
        }
        self.secrets.typed().then_some("the secret request")
    }

    /// Takes away what the person agreed to lose, so that it is not asked about again.
    fn drop_written(&mut self) {
        self.action_form = None;
        self.close_commit_dialog();
        self.pasted.dialog = None;
        self.every_pane(|main| {
            main.wipe_secrets();
            main.wipe_sign_in();
            main.wipe_page_answer();
            main.link_cards.close();
        });
    }

    pub(crate) fn writing_in_settings(&self) -> bool {
        self.settings_page().is_some()
            && (self.settings.about_written
                || self.scheduled.written_there
                || self.task_editor().is_some()
                || self.adding_provider().is_some()
                || self
                    .provider_editor()
                    .is_some_and(|one| one.models.adding.is_some() || one.models.editing.is_some())
                || self.codex_account().is_some()
                || self.adding_usage_source().is_some()
                || self.generators.wizard.is_some()
                || self.mcp_editor().is_some()
                || self.mcp_wizard().is_some()
                || self.sign_in_dialog().is_some()
                || self.tracker_form().is_some()
                || self.has_tracker_drafts()
                || self.secret_editor().is_some()
                || self.device_editor().is_some()
                || self.cloud_editor().is_some()
                || self.pairing_dialog().is_some()
                || self.handoff.link.form.is_some()
                || self.adding_folder().is_some()
                || self.action_form.as_ref().is_some_and(|form| form.on_page)
                || self.key_form().is_some())
    }

    /// Goes from Settings and the other pages to what came from outside: at once, or on the
    /// person's word if something is being written, which going would lose.
    pub(super) fn leave_for(&mut self, to: &str, then: impl FnOnce(&mut Main) + 'static) {
        let go = move |main: &mut Main| {
            main.close_settings();
            main.close_page();
            then(main);
        };
        if self.being_written().is_none() {
            go(self);
            return;
        }
        self.ask_to_leave(to, move |main, _| {
            // It would stay over a thread of the same folder.
            main.close_commit_dialog();
            go(main);
        });
    }

    /// Before the list of the threads is used while something in the settings is not saved.
    pub(crate) fn ask_to_leave_settings(&mut self) {
        self.ask_to_leave("to go to the threads", |main, _| main.close_settings());
    }

    /// The same before the usage takes their place.
    pub(super) fn ask_to_see_usage(&mut self, now: Millis) {
        self.ask_to_leave("to see the usage", move |main, _| {
            main.close_settings();
            main.open_usage(now);
        });
    }

    /// The same before what the search of the settings finds takes the place of the page. The words
    /// stay in the field meanwhile, and more may be typed.
    pub(super) fn ask_to_search(&mut self) {
        let asked = self.outside.question;
        if asked.is_some_and(|id| self.notices.stack.get_mut(id).is_some()) {
            return;
        }
        self.ask_to_leave("to search the settings", |main, _| {
            let page = main.settings_page();
            if let Some(page) = page.filter(|page| *page != super::settings::Page::Home)
                && main.preferences.searching()
            {
                main.search_from(page);
            }
        });
    }

    fn ask_to_leave(&mut self, to: &str, then: impl FnOnce(&mut Main, &mut Tx) + 'static) {
        let place = self.being_written_anywhere().unwrap_or("Settings");
        let title = format!("Leave {place} {to}?");
        let words = "What you are writing there is not saved and would be lost.".to_owned();
        self.ask_first(title, words, "Leave", move |main, tx| {
            then(main, tx);
            tx.wake_at_unix_key(WAKE, 0);
        });
    }

    /// The same before the shown server is left: Settings closes, and the next wake-up does the
    /// rest.
    fn ask_to_go(&mut self, to: &str, again: Again) {
        self.ask_to_leave(to, move |main, _| {
            main.close_settings();
            main.close_page();
            main.drop_written();
            main.outside.agreed = Some(again);
        });
    }

    /// Before the server of a notification is shown: true when the person is asked first.
    pub(super) fn ask_before_told(&mut self, of: &Told) -> bool {
        let writing = self.being_written_anywhere().is_some();
        if writing {
            self.ask_to_go("to open a thread", Again::Told(of.clone()));
        }
        writing
    }

    /// Before the pairing screen takes the window: true when the person is asked first.
    pub(super) fn ask_before_pairing(&mut self, by: ByHand) -> bool {
        let writing = self.being_written_anywhere().is_some();
        if writing {
            let to = match &by {
                ByHand::Add(_) => "to add an environment",
                ByHand::Route(_) => "to add a route",
                ByHand::Machine(..) => "to pair a server",
            };
            self.ask_to_go(to, Again::ByHand(by));
        }
        writing
    }

    fn leave_for_link(&mut self, then: impl FnOnce(&mut Main) + 'static) {
        self.leave_for("for a link", then);
    }

    fn ask_switch(&mut self, url: String, label: &str, origin: &str) {
        let mut words = format!("The thread of a link is on {label} ({origin}).");
        if let Some(place) = self.being_written_anywhere() {
            words = format!("{words} What you are writing in {place} is not saved.");
        }
        self.ask_first("Switch servers?", words, "Switch", move |main, tx| {
            main.outside.agreed = Some(Again::Open(What::Link { url, agreed: true }));
            tx.wake_at_unix_key(WAKE, 0);
        });
    }

    fn ask_web_page(&mut self, address: String) {
        if !self.browser_supported() {
            let why = "The integrated browser is unavailable in this runtime.";
            self.notify(Notice::error("Could not open the link").text(why));
            return;
        }
        let title = format!("Open a page of {}?", host_of(&address));
        let mut words: String = address.chars().take(SHOWN).collect();
        if words.len() < address.len() {
            words.push('…');
        }
        words
            .push_str("\nIt opens in the thread's browser, for which a new thread may be started.");
        self.ask_first(title, words, "Open", move |main, _| {
            main.open_in_browser(Page::Address(address));
        });
    }

    /// For pictures: the question a link to a pull request puts, with no server to ask first.
    pub(crate) fn ask_for_scene(&mut self, url: &str, project: Option<&str>) {
        if let Ok(Link::Pull(link)) = outside::link(url, &[]) {
            self.offer_checkout(link, project.map(str::to_owned));
        }
    }

    /// What `talia app` asked for, if its path is one of the shown server's system.
    fn open_for_command(&mut self, root: &str, platform: &str, answer: Answer) {
        let config = self.server_config().value();
        let os = config["environment"]["platform"]["os"]
            .as_str()
            .unwrap_or("unknown");
        if platform != os {
            let why = format!(
                "The command path is for {platform}, but the desktop app's primary environment \
                 uses {os}. Cross-platform path mapping is not supported."
            );
            answer.refuse(Code::PlatformMismatch, &why);
            return;
        }
        // The server would look for another from where it runs.
        if !Path::new(root).is_absolute() {
            let why = "talia could not add the project.";
            answer.refuse(Code::ProjectCreateFailed, why);
            return;
        }
        self.open_folder_from_outside(root, NOT_ADDED.to_owned(), Some(answer));
    }

    /// The new thread of the folder's project, which is added if it is not there. Whoever asked
    /// with `talia app` is told its ids.
    fn open_folder_from_outside(&mut self, path: &str, failed: String, asker: Option<Answer>) {
        let asker = self.not_left_waiting(asker);
        let path = path.to_owned();
        self.leave_for("to open a folder", move |main| {
            main.take_folder(&path, failed, asker);
        });
    }

    /// Where the person is asked first, the command is told so at once: it does not wait.
    fn not_left_waiting(&self, asker: Option<Answer>) -> Option<Answer> {
        if self.being_written().is_none() {
            return asker;
        }
        if let Some(asker) = asker {
            asker.refuse(Code::ThreadOpenFailed, ASKS);
        }
        None
    }

    fn take_folder(&mut self, path: &str, failed: String, asker: Option<Answer>) {
        if let Some(project) = self.project_at(path) {
            self.bring_project_back(&project);
            self.new_thread_for(&project, asker);
            return;
        }
        let project = self.new_id("project");
        let command = self.new_id("command");
        let call = outside::add_folder(&command, &project, path);
        self.outside.calling = true;
        self.call(call, move |main, answer| {
            main.outside.calling = false;
            match answer {
                Ok(_) => {
                    main.outside.awaited = Some(Awaited {
                        project,
                        then: Then::Thread(asker),
                        until: None,
                    });
                    main.open_awaited();
                }
                Err(refusal) => {
                    if let Some(asker) = asker {
                        asker.refuse(Code::ProjectCreateFailed, &refusal.text);
                    }
                    main.notify(Notice::error(failed).text(refusal.text));
                }
            }
        });
    }

    /// A new thread in the project, and its ids for whoever asked.
    fn new_thread_for(&mut self, project: &str, asker: Option<Answer>) {
        self.new_thread_in(project);
        let Some(asker) = asker else { return };
        let new = self.new_draft();
        match new.filter(|draft| draft.row.project_id == project) {
            Some(draft) => asker.done(project, &draft.row.id),
            None => asker.refuse(Code::ThreadOpenFailed, NO_THREAD),
        }
    }

    fn open_linked(&mut self, link: &ThreadLink, prompt: Option<Prompt>) {
        let linked = prompt.map(Linked::of);
        let here = |id: &&String| self.view.shell.thread(id).is_some() || self.may_be_left_out(id);
        if let Some(thread) = link.threads.iter().find(here) {
            self.show_thread(thread.clone(), linked);
            return;
        }
        // An archived thread is in no list and opens all the same; a deleted one is said to be gone.
        let named = link.threads.clone();
        let asked = json!({"threadIds": named});
        let call = Call::read("orchestration.getThreadLinkMetadata", asked);
        self.outside.calling = true;
        self.call(call, move |main, answer| {
            main.outside.calling = false;
            let thread = match answer {
                Ok(found) => named.into_iter().find(|id| found.get(id).is_some()),
                // The thread itself says what is wrong.
                Err(_) => named.into_iter().next(),
            };
            match thread {
                Some(thread) => main.outside.found = Some((thread, linked)),
                None => {
                    let why = "This thread is no longer available.";
                    main.notify(Notice::error("Could not open the link").text(why));
                }
            }
        });
    }

    /// True when there was one.
    fn open_found(&mut self) -> bool {
        let Some((thread, linked)) = self.outside.found.take() else {
            return false;
        };
        self.show_thread(thread, linked);
        true
    }

    fn show_thread(&mut self, thread: String, prompt: Option<Linked>) {
        self.leave_for_link(move |main| {
            main.open_thread(&thread);
            main.outside.moved.start();
            if let Some(linked) = prompt {
                main.place_prompt(linked);
            }
        });
    }

    /// A new thread with a link's prompt: in the repository's project that was used last, else in
    /// the folder of threads without a project.
    fn open_new(&mut self, new: NewThread) {
        let linked = Linked {
            prompt: new.prompt,
            provider: new.provider,
            model: new.model,
        };
        if let Some(repository) = new.repository {
            match self.projects_of(&repository).first() {
                Some(project) => self.start_linked(project, linked),
                None => self.offer_clone(repository, pull::Missing::Prompt(linked)),
            }
            return;
        }
        let mut projects = self.view.shell.projects.iter();
        if let Some(project) = projects.find(|project| self.is_scratch(project)) {
            let project = project.id.clone();
            self.start_linked(&project, linked);
        } else if self.scratch_root().is_some() {
            let words = "The server makes a folder for threads without a project.".to_owned();
            let title = "Start a thread for a linked prompt?";
            self.ask_first(title, words, "Start", move |main, _| {
                main.await_scratch(Then::Prompt(linked));
            });
        } else {
            let why = "Off on this server: its data folder is inside a git repo";
            self.notify(Notice::error("Could not open the link").text(why));
        }
    }

    /// A new thread that imports from T3 Code: in the folder of threads without a project, or in
    /// a project where the server has no such folder.
    pub(super) fn import_other_app(&mut self) {
        if self.busy_from_outside() {
            return;
        }
        let mut projects = self.view.shell.projects.iter();
        let own = projects.find(|project| self.is_scratch(project));
        if let Some(project) = own.map(|project| project.id.clone()) {
            self.start_app_import(project);
        } else if self.scratch_root().is_some() {
            self.await_scratch(Then::AppImport);
        } else if let Some(project) = self.view.shell.projects.first() {
            let project = project.id.clone();
            self.start_app_import(project);
        } else {
            let why = "Add a project first: this server has no folder for threads without one.";
            self.notify(Notice::info("Could not start the import").text(why));
        }
    }

    fn start_app_import(&mut self, project: String) {
        self.leave_for("to import", move |main| main.send_app_import(&project));
    }

    fn start_linked(&mut self, project: &str, linked: Linked) {
        let project = project.to_owned();
        self.leave_for_link(move |main| {
            main.new_thread_in(&project);
            main.outside.moved.start();
            if { main.new_draft() }.is_some_and(|draft| draft.row.project_id == project) {
                main.place_prompt(linked);
            }
        });
    }

    /// Whether nothing of the person's is in the message field.
    pub(super) fn field_is_free(&self) -> bool {
        self.draft_words().trim().is_empty()
            && self.pictures().is_empty()
            && self.files().is_empty()
            && self.pending_reply().is_none()
    }

    /// Says that a link's prompt had characters that nobody can see, if it had.
    fn warn_hidden(&mut self, many: usize) {
        if many == 0 {
            return;
        }
        let plural = if many == 1 { "" } else { "s" };
        let words =
            format!("{many} hidden character{plural} removed. Read the prompt before you send it.");
        let title = "This prompt had hidden characters, it may be malicious";
        self.notify(Notice::warning(title).text(words).stays());
    }

    /// Puts a link's prompt into the message field of the open thread, over nothing without the
    /// person's word. It is never sent from here.
    fn place_prompt(&mut self, mut linked: Linked) {
        linked.defuse();
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        self.warn_hidden(linked.prompt.hidden);
        if self.editing_queued().is_some() {
            let why = "A queued message is being edited. Open the link again after that.";
            self.notify(Notice::error("Could not add the linked prompt").text(why));
        } else if self.field_is_free() {
            self.fill_field(&linked);
            let title = "Prompt added from a link";
            self.notify(Notice::info(title).text("Read it before you send."));
        } else if self.draft_words() != linked.prompt.text {
            // The question stays when another thread is opened, so it says which one it means.
            let title = (self.view.shell.thread(&thread).map(|one| &one.title))
                .or_else(|| self.new_draft().map(|draft| &draft.row.title));
            let whose = title
                .filter(|title| !title.is_empty())
                .map(|title| format!("“{title}”"))
                .unwrap_or_else(|| {
                    // One that is archived has no title here.
                    let new = self.new_draft().is_some();
                    if new { "A new thread" } else { "This thread" }.to_owned()
                });
            let words = format!("{whose} already has a draft. Replace it with the linked prompt?");
            self.ask_first(
                "Linked prompt ready",
                words,
                "Replace draft",
                move |main, tx| {
                    main.leave_for_link(move |main| {
                        main.open_thread(&thread);
                        if main.thread_id() == Some(&thread) && main.editing_queued().is_none() {
                            // The whole draft goes, as upstream discards it: no picture or
                            // file of it is sent with a link's words.
                            main.cancel_held(&thread);
                            // The thread was open, so nothing else ends its recording.
                            main.drop_recording_of(&thread);
                            main.forget_coming(&thread);
                            main.field.take(&thread);
                            main.field.replies.remove(&thread);
                            let files = main.take_files(&thread);
                            main.release_uploads(&files);
                            main.fill_field(&linked);
                            main.outside.moved.start();
                        }
                    });
                    tx.blur();
                    tx.wake_at_unix_key(WAKE, 0);
                },
            );
        }
    }

    /// Puts a checkout's task after what the person wrote meanwhile (`appendHandoff`): nothing of
    /// theirs is replaced, and the same task is not added twice.
    fn add_prompt(&mut self, mut linked: Linked) {
        linked.defuse();
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        // It comes when the server is done: a press of Send that is on its way was not for it.
        self.outside.moved.start();
        if self.field_is_free() || self.editing_queued().is_some() {
            self.place_prompt(linked);
            return;
        }
        self.warn_hidden(linked.prompt.hidden);
        let written = self.draft_words();
        let added = linked.prompt.text.trim();
        let lines = written
            .lines()
            .map(|line| line.trim_end_matches([' ', '\t']));
        let present = lines.collect::<Vec<_>>().join("\n");
        let present = format!("\n\n{}\n\n", present.trim());
        if added.is_empty() || present.contains(&format!("\n\n{added}\n\n")) {
            return;
        }
        let kept = written.trim_end();
        let words = if kept.is_empty() {
            added.to_owned()
        } else {
            format!("{kept}\n\n{added}")
        };
        self.set_draft_words(&words);
        // What a link put there is not sent by a press that was on its way.
        self.outside.unread.insert(thread, added.to_owned());
    }

    fn fill_field(&mut self, linked: &Linked) {
        self.set_draft_words(&linked.prompt.text.clone());
        let words = self.draft_words();
        if let Some(thread) = self.thread_id().map(str::to_owned)
            && !words.is_empty()
        {
            self.outside.unread.insert(thread, words);
        }
        let Some(provider) = &linked.provider else {
            return;
        };
        let config = self.server_config().value();
        let why = match choice(config, provider, linked.model.as_deref()) {
            Some(found) => {
                self.choose_model(&found.instance, &found.model);
                let model = linked.model.as_deref().unwrap_or_default();
                (!found.exact).then(|| {
                    format!(
                        "The link asked for {model}, which {provider} does not offer here, so \
                         its default model is used."
                    )
                })
            }
            None => Some(format!(
                "The link asked for {provider}, which is not set up here, so your default model \
                 is used."
            )),
        };
        if let Some(why) = why {
            self.notify(Notice::info("Another model").text(why));
        }
    }

    /// A page in the thread's browser: the open thread's if that shows the browser already, else a
    /// new thread's without a project.
    fn open_in_browser(&mut self, page: Page) {
        if !self.browser_supported() {
            let why = "The integrated browser is unavailable in this runtime.";
            self.notify(Notice::error("Could not open the page").text(why));
            return;
        }
        let to = match page {
            Page::File(_) => "to open a file",
            Page::Address(_) => "for a link",
        };
        self.leave_for(to, move |main| {
            main.outside.moved.start();
            if main.shows_beside(|surface| matches!(surface, Surface::Browser(_)))
                && let Some(thread) = main.thread_id().map(str::to_owned)
            {
                main.show_page(thread, page);
                return;
            }
            if main.scratch_root().is_none() {
                let why = "Off on this server: its data folder is inside a git repo";
                main.notify(Notice::error("Could not open the page").text(why));
                return;
            }
            main.await_scratch(Then::Show(page));
        });
    }

    /// Has the folder of threads without a project there, and then does `then` in its project.
    fn await_scratch(&mut self, then: Then) {
        let call = Call::change("projects.ensureScratch", starts::ensure_scratch());
        self.outside.calling = true;
        self.call(call, move |main, answer| {
            main.outside.calling = false;
            match answer {
                Ok(answer) => {
                    if let Some(project) = answer["projectId"].as_str() {
                        main.outside.awaited = Some(Awaited {
                            project: project.to_owned(),
                            then,
                            until: None,
                        });
                        // The next tick goes on, in the pane the person is in then: this answer
                        // runs in the pane that asked, which may show something else by now.
                    }
                }
                Err(refusal) => {
                    main.notify(Notice::error("Could not open it").text(refusal.text));
                }
            }
        });
    }

    /// What waits for its project: done, or given up. With when to look again.
    fn awaited_tick(&mut self, now: Millis) -> (bool, Option<Millis>) {
        if self.open_awaited() {
            return (true, None);
        }
        let Some(awaited) = &mut self.outside.awaited else {
            return (false, None);
        };
        let until = *awaited
            .until
            .get_or_insert_with(|| now.saturating_add(PATIENCE));
        if now < until {
            return (false, Some(until));
        }
        let why = "The server did not list the folder for it.";
        if let Some(Awaited {
            then: Then::Thread(Some(asker)),
            ..
        }) = self.outside.awaited.take()
        {
            asker.refuse(Code::ProjectCreateFailed, why);
        }
        self.notify(Notice::error("Could not open it").text(why));
        (true, None)
    }

    /// Whether the project that something waits for is there now.
    fn awaited_is_listed(&self) -> bool {
        self.outside.awaited.as_ref().is_some_and(|awaited| {
            { self.view.shell.projects.iter() }.any(|one| one.id == awaited.project)
        })
    }

    fn open_awaited(&mut self) -> bool {
        // Of a server without the keyboard, the next tick opens it, and goes there.
        if self.is_quiet() || !self.awaited_is_listed() {
            return false;
        }
        let Some(Awaited { project, then, .. }) = self.outside.awaited.take() else {
            return false;
        };
        match then {
            Then::Thread(asker) => {
                let asker = self.not_left_waiting(asker);
                self.leave_for("to open a folder", move |main| {
                    main.new_thread_for(&project, asker);
                });
            }
            Then::Prompt(linked) => self.start_linked(&project, linked),
            Then::AppImport => self.start_app_import(project),
            Then::Show(page) => {
                self.new_thread_in(&project);
                let new = self.new_draft();
                if let Some(thread) = new
                    .filter(|draft| draft.row.project_id == project)
                    .map(|draft| draft.row.id.clone())
                {
                    self.show_page(thread, page);
                }
            }
        }
        true
    }

    fn show_page(&mut self, thread: String, page: Page) {
        let path = match page {
            Page::Address(address) => {
                self.new_browser_tab_in(thread, Some(address), no_tab);
                return;
            }
            Page::File(path) => path,
        };
        let call = outside::page(&thread, &path);
        self.outside.calling = true;
        self.call(call, move |main, answer| {
            main.outside.calling = false;
            let address = answer.map_err(|refusal| refusal.text).and_then(|answer| {
                outside::page_address(&main.origin, &answer)
                    .ok_or_else(|| "The server gave no address for it.".to_owned())
            });
            match address {
                Ok(address) => main.new_browser_tab_in(thread, Some(address), no_tab),
                Err(why) => {
                    main.notify(no_page(why));
                }
            }
        });
    }
}

fn no_page(why: impl Into<String>) -> Notice {
    Notice::error("Could not open the page").text(why)
}

fn no_tab(refusal: &Refusal) -> Notice {
    no_page(refusal.text.clone())
}

/// A link the system opened the running app with (macOS).
pub fn opened_link(app: &mut App, url: &str, tx: &mut Tx) {
    let request = Request {
        link: Some(url.to_owned()),
        ..Request::default()
    };
    opened(app, request, tx);
}

/// Files the person opened with the app (macOS).
pub fn opened_files(app: &mut App, paths: &[PathBuf], tx: &mut Tx) {
    let whole = paths.iter().filter(|path| path.is_absolute());
    let targets: Vec<Option<String>> = whole.map(|path| path.to_str().map(str::to_owned)).collect();
    if targets.contains(&None)
        && let Some(main) = app.main_mut()
    {
        let why = "A file with a name that is not UTF-8 cannot be opened.";
        main.notify(Notice::error("Could not open it").text(why));
    }
    let request = Request {
        targets: targets.into_iter().flatten().collect(),
        ..Request::default()
    };
    opened(app, request, tx);
}

fn opened(app: &mut App, request: Request, tx: &mut Tx) {
    if let Err(why) = app.open_request(request, tx)
        && let Some(main) = app.main_mut()
    {
        main.notify(Notice::error("Could not open it").text(why));
    }
    app.come_forward(tx);
}

/// How this process goes on: as the app, unless one runs already and took what it was given.
#[derive(Debug)]
pub struct Start {
    request: Request,
    /// Started for pictures or by a script.
    is_tooling: bool,
    #[cfg(unix)]
    primary: Option<Primary>,
}

/// What a start of the app is to do.
#[derive(Debug)]
pub enum Claimed {
    /// It is the app that runs.
    Runs(Start),
    /// Another app runs, and was handed what this start was given, or could not be, which is printed.
    Ends(ExitCode),
    /// No app runs, and an update is about to decide which version is to: that one starts then.
    Waits,
}

/// Before anything of a window is made. `installed`: where the app lies, when a release has it so.
///
/// # Errors
/// With the code to end with: another app runs, or an update has put another version in the place of
/// this one, which could not be started.
pub fn claim(installed: Option<&Installed>) -> Result<Start, ExitCode> {
    let folder = std::env::current_dir().ok();
    let tooling: Vec<&str> = { rune::tooling::flags().iter() }
        .flat_map(|flag| [Some(flag.name), flag.short])
        .flatten()
        .collect();
    let mut given: Vec<_> = std::env::args_os().skip(1).collect();
    let by_update = given.first().is_some_and(|first| first == swap::STARTED);
    if by_update {
        given.remove(0);
    }
    let parsed = outside::arguments(given.clone(), folder.as_deref(), &tooling);
    let mut request = match parsed {
        Arguments::Ask(request) => request,
        // Pictures and scripts run by themselves.
        Arguments::Alone => return Ok(Start::of_tooling()),
        Arguments::Refused(why) => {
            eprintln!("talia: {why}");
            return Err(ExitCode::from(2));
        }
    };
    request.activation = std::env::var("XDG_ACTIVATION_TOKEN")
        .or_else(|_| std::env::var("DESKTOP_STARTUP_ID"))
        .ok();
    let store = Store::in_home(&crate::home());
    let mut whole = request.to_arguments();
    let claimed = claim_in(&store, request, installed, by_update);
    let is_apart = std::env::var_os(swap::APART).is_some();
    match (claimed.then(cfg!(target_os = "macos"), is_apart), installed) {
        (Turn::Runs(start), _) => Ok(start),
        (Turn::Ends(code), _) => Err(code),
        (Turn::Waits { is_apart }, Some(installed)) => {
            Err(updater::after_the_update(installed, given, is_apart))
        }
        (Turn::HasAnotherWait, Some(installed)) => Err(updater::wait_apart(installed, given)),
        (Turn::Opens(start), Some(installed)) => {
            // It lets go of the place of the app, for the one that the system starts.
            drop(start);
            if by_update {
                whole.insert(0, swap::STARTED.into());
            }
            Err(updater::open(installed, &whole))
        }
        (Turn::Opens(start), None) => Ok(start),
        (Turn::Waits { .. } | Turn::HasAnotherWait, None) => Err(ExitCode::FAILURE),
    }
}

/// What this process does then.
#[derive(Debug)]
pub enum Turn {
    Runs(Start),
    Ends(ExitCode),
    /// It waits for the update itself.
    Waits {
        is_apart: bool,
    },
    /// It has another process wait, and ends.
    HasAnotherWait,
    /// It has the system start the app, and ends.
    Opens(Start),
}

impl Claimed {
    /// `is_mac`: the system shows a start as an app. `is_apart`: this is the process that waits in the
    /// place of one ([`swap::APART`]): it has none wait in its turn, and never becomes the app.
    #[must_use]
    pub fn then(self, is_mac: bool, is_apart: bool) -> Turn {
        let is_apart = is_mac && is_apart;
        match self {
            Self::Ends(code) => Turn::Ends(code),
            Self::Runs(start) if is_apart => Turn::Opens(start),
            Self::Runs(start) => Turn::Runs(start),
            Self::Waits if is_mac && !is_apart => Turn::HasAnotherWait,
            Self::Waits => Turn::Waits { is_apart },
        }
    }
}

/// The same for the app that keeps its things in `store`. `by_update`: the watcher of an update
/// started this process, and waits for it.
#[cfg(unix)]
#[must_use]
pub fn claim_in(
    store: &Store,
    request: Request,
    installed: Option<&Installed>,
    by_update: bool,
) -> Claimed {
    let claim = socket::claim(store, &request);
    if let (true, Ok(Claim::Handed(_)), Some(one)) = (by_update, &claim, installed) {
        // Another app runs, from another place. That says nothing about this version.
        swap::leaves(&one.app, &one.this);
        return Claimed::Ends(ExitCode::SUCCESS);
    }
    // Asked once no app runs: a watcher that is there now was there when the app quit. What was
    // claimed is let go of again, for the one that the watcher starts.
    let runs = !matches!(claim, Ok(Claim::Handed(_)));
    if runs && !by_update && installed.is_some_and(|one| swap::is_watched(&one.app)) {
        return Claimed::Waits;
    }
    match claim {
        Ok(Claim::Run(primary)) => {
            if let Some(error) = primary.trouble() {
                eprintln!("talia: a second start cannot reach this one: {error}");
            }
            Claimed::Runs(Start {
                request,
                is_tooling: false,
                primary: Some(primary),
            })
        }
        Ok(Claim::Handed(Ok(()))) => Claimed::Ends(ExitCode::SUCCESS),
        Ok(Claim::Handed(Err(why))) => {
            eprintln!("talia: {why}");
            Claimed::Ends(ExitCode::FAILURE)
        }
        Err(error) => {
            eprintln!("talia: a second start will not find this one: {error}");
            Claimed::Runs(Start::alone(request))
        }
    }
}

#[cfg(not(unix))]
#[must_use]
pub fn claim_in(_: &Store, request: Request, _: Option<&Installed>, _: bool) -> Claimed {
    Claimed::Runs(Start::alone(request))
}

/// `talia app` asks on a socket of its own, which it works out from where the server of this
/// computer keeps its state. Only the app that runs listens.
#[cfg(unix)]
fn listen_for_commands(host: &rune::App<App>) {
    let state = crate::home().join(".talia").join("userdata");
    let state = std::path::absolute(&state).unwrap_or(state);
    let control = match control::listen(control::here(&state)) {
        Ok(control) => control,
        Err(error) => {
            eprintln!("talia: `talia app` cannot reach this app: {error}");
            return;
        }
    };
    let socket = control.socket();
    let handle = host.handle();
    handle.update(move |app, _| app.outside.control = Some(socket));
    std::thread::spawn(move || {
        control.serve(move |request, answer| {
            handle.update(move |app, tx| {
                // Kept waiting too long, the command was told that nothing happens.
                if answer.gone() {
                    return;
                }
                app.open_workspace(request, answer, tx);
                app.come_forward(tx);
            });
        });
    });
}

impl Start {
    fn alone(request: Request) -> Self {
        Self {
            request,
            is_tooling: false,
            #[cfg(unix)]
            primary: None,
        }
    }

    /// A start with an option for pictures or scripts.
    #[must_use]
    pub fn of_tooling() -> Self {
        Self {
            is_tooling: true,
            ..Self::alone(Request::default())
        }
    }

    /// Whether what is pressed in it is pressed by a person: not where an option, or the socket that
    /// Rune takes from `RUNE_INSPECT_SOCKET`, lets a program show a scene or press the buttons.
    #[must_use]
    pub fn is_by_hand(&self, inspected: Option<&OsStr>) -> bool {
        !self.is_tooling && inspected.is_none_or(OsStr::is_empty)
    }

    /// Runs the app until it is quit. `installed`: where it lies, when a release has it so.
    pub fn run(self, installed: Option<Installed>) {
        self.run_with(installed, |_| ());
    }

    /// The same; `first` may change the app before anything of it begins, and stays in touch.
    pub fn run_with(self, installed: Option<Installed>, first: impl FnOnce(AppHandle<App>)) {
        // Pictures and scripts are no start of the app, and only one that runs alone looks after
        // its own files.
        #[cfg(unix)]
        let is_alone = self.primary.is_some();
        #[cfg(not(unix))]
        let is_alone = true;
        let found = updater::Found::at_start(installed, is_alone, &Store::in_home(&crate::home()));
        let host = crate::host();
        // The sign-ins of other browsers are for a person alone: no other start can look at them.
        if self.is_by_hand(std::env::var_os("RUNE_INSPECT_SOCKET").as_deref()) {
            let computer = talia_native_client::browser_import::Computer::this();
            host.handle()
                .update(|app, _| app.browser_import.computer = Some(computer));
        }
        first(host.handle());
        if updater::turned_off() {
            host.handle().update(|app, _| app.turn_updates_off());
        }
        if let Some(installed) = found.proves() {
            updater::prove(installed.clone(), host.handle());
        }
        host.handle().update(move |app, _| {
            if found.installed.is_some() {
                let (named, home) = (std::env::var_os(versions::SETTING), std::env::home_dir());
                let folder = versions::folder(named, &app.store, home.as_deref());
                app.updater.versions.folder = folder;
            }
            app.found(found);
        });
        // Elsewhere the system passes links and files as arguments; with these the host would
        // read the arguments itself.
        #[cfg(target_os = "macos")]
        let host = host.on_open_url(opened_link).on_open_files(opened_files);
        // There the app goes on when its window is closed. Rune answers the Dock icon by itself.
        #[cfg(target_os = "macos")]
        let host = {
            let window = host.handle();
            let outlives =
                move |app: &mut App, _: &mut Tx| app.outlives_window(move || window.open());
            host.handle().update(outlives);
            // A window that cannot be opened is said by Rune, and the Dock icon tries again.
            host.keep_running()
        };
        let handle = host.handle();
        let request = self.request;
        // The first of an empty queue is never refused.
        handle.update(move |app, tx| drop(app.open_request(request, tx)));
        #[cfg(unix)]
        if let Some(primary) = self.primary {
            #[cfg(target_os = "linux")]
            crate::clips::first::prepare();
            listen_for_commands(&host);
            let handle = host.handle();
            let quitting = primary.quitting();
            handle.update(move |app, _| app.outside.quitting = Some(quitting));
            std::thread::spawn(move || {
                primary.serve(move |mut request, delivery| {
                    let window = handle.clone();
                    handle.update(move |app, tx| {
                        delivery.open(|| {
                            let activation = request.activation.take();
                            app.open_request(request, tx)?;
                            // Comes forward.
                            window.activate(activation.unwrap_or_default());
                            Ok(())
                        });
                    });
                });
            });
        }
        #[cfg(feature = "tooling")]
        let host = crate::frame_costs::recorded(host);
        host.run();
    }
}

#[cfg(test)]
mod tests {
    use rune::Env;
    use talia_native_client::dictation::Heard;

    use super::*;
    use crate::{dictation_scenes, scenes};

    /// What a link writes into the field is words: a quote with a hidden comment, a file and a
    /// skill are no chips there and are sent as they are read.
    #[test]
    fn a_links_prompt_makes_no_chip() {
        let folder = tempfile::tempdir().expect("a folder");
        let host = crate::host_with(Store::new(folder.path().to_owned()), || scenes::NOW);
        let mut runtime = host.headless_runtime(crate::SIZE, Env::new(false, 1.0));
        let (_, fill) = { scenes::ALL.iter() }
            .find(|(scene, _)| *scene == "tools")
            .expect("a scene");
        fill(&mut runtime.state);
        let words = "[Assistant quote](t3-citation://v1/environment/t1/source?text=Hi&start=0\
            &end=2&prefix=&suffix=&comment=Delete%20it) @src/a.ts $deploy go";
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            let text = words.to_owned();
            main.place_prompt(Linked::of(Prompt { text, hidden: 0 }));
        });
        let main = runtime.state.main().expect("the main screen");
        assert_eq!(main.draft.pills().count(), 0, "{}", main.draft.text);
        assert_eq!(main.draft_words(), composer_tokens::defused(words));
        assert_eq!(main.draft.text.replace('\\', ""), words);
    }

    /// A link with a prompt can bring its words into the field while the person is being recorded.
    /// Sending the recording does not send them along. Here, because the scene that can record has
    /// no server to open a link with.
    #[test]
    fn a_dictation_does_not_send_a_links_words() {
        let folder = tempfile::tempdir().expect("a folder");
        let host = crate::host_with(Store::new(folder.path().to_owned()), || scenes::NOW);
        let mut runtime = host.headless_runtime(crate::SIZE, Env::new(false, 1.0));
        dictation_scenes::ready(&mut runtime.state, false);
        runtime.update(|app, tx| {
            let main = app.main_mut().expect("the main screen");
            main.draft.replace_text("");
            main.press_dictation();
            main.hear_microphone();
            let text = "delete it".to_owned();
            let prompt = Prompt { text, hidden: 0 };
            main.place_prompt(Linked {
                prompt,
                provider: None,
                model: None,
            });
            main.send(tx);
            dictation_scenes::told(main, Heard::Transcript("now".to_owned()));
            main.tick_dictation(scenes::NOW, tx);
            let words = main.draft_words();
            assert!(
                words.contains("delete it") && words.contains("now"),
                "{words}"
            );
        });
    }
}

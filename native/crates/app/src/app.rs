//! The app's state and everything that changes it. The views only read it; their handlers call the
//! methods here. Nothing here waits: the server is on a thread of its own ([`talia_native_client`])
//! and [`poll`] takes what it has published.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rune::{Latest, TextEdit, Tx, WakeKey, Waker};
use talia_native_client::connection::State as Connection;
use talia_native_client::http::pair_blocking;
use talia_native_client::output::Detail;
use talia_native_client::requests::{self, Answer, Approval, Asked, Decision, Reply};
use talia_native_client::send::{Outgoing, Picture};
use talia_native_client::shell::{ThreadRow, ThreadState};
use talia_native_client::thread::{Kind, Older, ThreadView};
use talia_native_client::time::{Millis, age_changes_in, working_changes_in};
use talia_native_client::timeline::{Row, rows};
use talia_native_client::{Action, Client, Event, Session, Store, View};

use crate::field::Field;
use crate::look::Look;
use crate::printed::WHOLE;
use crate::thread::SCROLL;

/// The one timer of the window.
const TIME: WakeKey = WakeKey::new(1);
/// How long a chosen answer is shown before the next question, as in the web app.
const ADVANCE_AFTER: Millis = 200;

pub struct App {
    pub screen: Screen,
    pub looks: [Look; 2],
    /// Light or dark; none follows the system.
    pub dark: Option<bool>,
    /// Takes what is typed into a field that has just gone.
    pub nowhere: TextEdit,
    /// Read once per change, so that a picture of a scene is always the same.
    pub now: Millis,
    clock: fn() -> Millis,
    /// The clipboard's picture, for a paste. Tests give their own.
    pub clipboard: fn() -> Option<Picture>,
    store: Store,
    waker: Option<Waker>,
}

pub enum Screen {
    Pairing(Box<Pairing>),
    Main(Box<Main>),
}

/// The first screen, until there is a session.
#[derive(Default)]
pub struct Pairing {
    pub link: TextEdit,
    pub phase: Phase,
    answer: Latest<Result<Session, String>>,
}

#[derive(Default, Debug, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Editing,
    /// The server is asked.
    Asking,
    Refused(String),
}

/// Where the actions go: to a server, or in scenes and tests into a list.
pub enum Server {
    Live(Client),
    Scripted(Vec<Action>),
}

pub struct Main {
    pub field: Field,
    pub server: Server,
    pub view: View,
    /// The thread the user chose. The view follows a moment later.
    selected: Option<String>,
    pub rows: Vec<Entry>,
    /// Another one whenever `rows` is.
    pub revision: u64,
    /// Folds and tool calls the user has opened, by the key of the row.
    pub open: HashSet<String>,
    pub draft: TextEdit,
    /// What the sidebar looks for.
    pub search: TextEdit,
    pub sidebar_hidden: bool,
    /// The sidebar's shelves, as the user left them.
    pub working_open: Option<bool>,
    pub settled_open: Option<bool>,
    /// Threads left behind, and threads gone back from.
    past: Vec<String>,
    ahead: Vec<String>,
    /// Of the threads that are not open.
    drafts: HashMap<String, String>,
    pub notice: Option<String>,
    /// What the server calls its machine.
    pub environment: String,
    /// The user has put the details card away.
    pub details_hidden: bool,
    /// The list of the project's other actions is open.
    pub actions_open: bool,
    /// A new action is being written.
    pub action_form: Option<crate::actions::Form>,
    /// What was done on the card of an approval that waits, by request.
    cards: HashMap<String, Card>,
    /// The questions that wait, by request.
    asks: HashMap<String, Ask>,
    /// The request whose question the message field answers now.
    asking: Option<Asking>,
    /// When a chosen answer goes on to the next question.
    advance_at: Option<Millis>,
}

/// What was done on an approval card.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Card {
    /// The answer is under way.
    pub responding: bool,
    /// "Always allow this session" is on.
    pub always: bool,
    /// The options behind "More" are shown.
    pub more: bool,
    /// The diffs are shown.
    pub diff: bool,
    pub error: Option<String>,
}

/// How far the questions of one request are.
#[derive(Debug, Default)]
pub struct Ask {
    thread: String,
    pub index: usize,
    /// By question.
    pub answers: HashMap<String, Answer>,
    /// The answer or the dismissal is under way.
    pub responding: bool,
    pub collapsed: bool,
    pub error: Option<String>,
}

struct Asking {
    request: String,
    /// The message that was being written; it comes back after the question.
    kept: String,
}

/// A row and a number that changes with it, for `memo`.
pub struct Entry {
    pub row: Row,
    pub version: u64,
    pub aside: Aside,
}

/// What a row draws besides what is in it.
#[derive(Clone, Default)]
pub struct Aside {
    /// What an open tool call has asked the server for; for an approval, one for each file whose
    /// diff is shown.
    pub details: Vec<Option<Arc<Detail>>>,
    pub card: Card,
    /// All of a long command is shown.
    pub whole: bool,
}

impl PartialEq for Aside {
    /// Without comparing texts: a detail that did not change is the same `Arc`.
    fn eq(&self, other: &Self) -> bool {
        let same = |one: &Option<Arc<Detail>>, other: &Option<Arc<Detail>>| match (one, other) {
            (Some(one), Some(other)) => Arc::ptr_eq(one, other),
            (one, other) => one.is_none() && other.is_none(),
        };
        self.card == other.card
            && self.whole == other.whole
            && self.details.len() == other.details.len()
            && { self.details.iter().zip(&other.details) }.all(|(one, other)| same(one, other))
    }
}

impl Pairing {
    /// The form as it looks after a link was refused.
    #[must_use]
    pub fn refused(link: &str, reason: &str) -> Self {
        Self {
            link: TextEdit::new(link),
            phase: Phase::Refused(reason.to_owned()),
            ..Self::default()
        }
    }
}

impl App {
    #[must_use]
    pub fn new(store: Store, clock: fn() -> Millis) -> Self {
        Self {
            screen: Screen::Pairing(Box::default()),
            clipboard: crate::clipboard::picture,
            looks: [Look::new(false), Look::new(true)],
            dark: None,
            nowhere: TextEdit::new(""),
            now: clock(),
            clock,
            store,
            waker: None,
        }
    }

    /// Now, for a handler: [`App::now`] is of the last change.
    #[must_use]
    pub fn time(&self) -> Millis {
        (self.clock)()
    }

    #[must_use]
    pub fn look(&self, dark: bool) -> &Look {
        &self.looks[usize::from(dark)]
    }

    #[must_use]
    pub fn main(&self) -> Option<&Main> {
        match &self.screen {
            Screen::Main(main) => Some(main),
            Screen::Pairing(_) => None,
        }
    }

    pub fn main_mut(&mut self) -> Option<&mut Main> {
        match &mut self.screen {
            Screen::Main(main) => Some(main),
            Screen::Pairing(_) => None,
        }
    }

    /// Stops the clock at `now`, for pictures of a real server.
    #[cfg(feature = "tooling")]
    pub(crate) fn stop_time(&mut self, now: Millis) {
        static STOPPED: std::sync::OnceLock<Millis> = std::sync::OnceLock::new();
        let _ = STOPPED.set(now);
        self.clock = || STOPPED.get().copied().unwrap_or_default();
        self.now = (self.clock)();
    }

    /// After the first frame: goes on with the session of the last time.
    pub fn resume(&mut self) {
        if let Some(session) = self.store.load() {
            self.enter(session);
        }
    }

    fn enter(&mut self, session: Session) {
        let waker = self.waker.clone();
        let environment = session.label.clone();
        let client = Client::start(session, move || {
            if let Some(waker) = &waker {
                waker();
            }
        });
        self.screen = match client {
            Ok(client) => {
                let mut main = Main::new(Server::Live(client));
                main.environment = environment;
                Screen::Main(Box::new(main))
            }
            Err(error) => Screen::Pairing(Box::new(Pairing::refused("", &error.to_string()))),
        };
    }

    pub fn pair(&mut self) {
        let waker = self.waker.clone();
        let Screen::Pairing(pairing) = &mut self.screen else {
            return;
        };
        if pairing.phase == Phase::Asking {
            return;
        }
        pairing.phase = match talia_native_client::Pairing::parse(&pairing.link.text) {
            Ok(link) => {
                if let Some(waker) = waker {
                    pairing.answer.set_waker(waker);
                }
                pairing.answer.request(link, |link| {
                    pair_blocking(&link).map_err(|error| error.to_string())
                });
                Phase::Asking
            }
            Err(error) => Phase::Refused(error.to_string()),
        };
    }

    /// Back to the first screen. The server keeps the old session until it ends by itself.
    pub fn pair_again(&mut self) {
        // A file that stays is overwritten by the next session.
        let _ = self.store.forget();
        self.screen = Screen::Pairing(Box::default());
    }

    /// When something drawn changes by itself: the age of a thread, or the length of a running turn.
    fn next_change(&self) -> Option<Millis> {
        let main = self.main()?;
        if matches!(main.server, Server::Scripted(_)) {
            return None;
        }
        let next = |then: Millis| self.now + age_changes_in(then, self.now);
        let ages = { main.view.shell.threads.iter() }
            .map(|row| match row.since {
                Some(since) => self.now + working_changes_in(self.now - since),
                None => next(row.at),
            })
            .min();
        let second = { main.works_since() }.map(|_| self.now - self.now % 1_000 + 1_000);
        ages.into_iter().chain(second).chain(main.advance_at).min()
    }

    fn take_pairing(&mut self) -> bool {
        let Screen::Pairing(pairing) = &mut self.screen else {
            return false;
        };
        match pairing.answer.take() {
            None => return false,
            Some(Err(reason)) => pairing.phase = Phase::Refused(reason),
            Some(Ok(session)) => {
                let kept = self.store.save(&session);
                self.enter(session);
                if let (Err(error), Some(main)) = (kept, self.main_mut()) {
                    main.notice = Some(format!("You will have to pair again: {error}"));
                }
            }
        }
        true
    }
}

pub fn setup(app: &mut App, waker: Waker) {
    app.waker = Some(waker);
}

/// Runs when something woke the window. True when there is something new to draw.
pub fn poll(app: &mut App, _clock: f64, tx: &mut Tx) -> bool {
    let mut changed = app.take_pairing();
    if let Some(main) = app.main_mut() {
        changed |= main.take_news(tx);
    }
    let now = (app.clock)();
    if let Some(main) = app.main_mut()
        && main.advance_at.is_some_and(|due| due <= now)
    {
        main.advance();
        changed = true;
    }
    changed |= app.next_change().is_some_and(|due| due <= now);
    if changed {
        app.now = now;
    }
    if let Some(due) = app.next_change() {
        tx.wake_at_unix_key(TIME, due);
    }
    changed
}

impl Main {
    #[must_use]
    pub fn new(server: Server) -> Self {
        Self {
            field: Field::default(),
            server,
            view: View {
                connection: Connection::START,
                shell: Arc::default(),
                thread: None,
                run: None,
                changes: None,
                details: Arc::default(),
                catalog: Arc::default(),
                branches: Arc::default(),
            },
            selected: None,
            rows: Vec::new(),
            revision: 0,
            open: HashSet::new(),
            draft: TextEdit::new(""),
            search: TextEdit::new(""),
            sidebar_hidden: false,
            working_open: None,
            settled_open: None,
            past: Vec::new(),
            ahead: Vec::new(),
            drafts: HashMap::new(),
            notice: None,
            environment: String::new(),
            details_hidden: false,
            actions_open: false,
            action_form: None,
            cards: HashMap::new(),
            asks: HashMap::new(),
            asking: None,
            advance_at: None,
        }
    }

    pub fn act(&mut self, action: Action) {
        match &mut self.server {
            Server::Live(client) => client.act(action),
            Server::Scripted(actions) => actions.push(action),
        }
    }

    fn take_news(&mut self, tx: &mut Tx) -> bool {
        let Server::Live(client) = &mut self.server else {
            return false;
        };
        let news = client.news();
        let events: Vec<Event> = std::iter::from_fn(|| client.event()).collect();
        let changed = news.is_some() || !events.is_empty();
        if let Some(view) = news {
            self.show(view, tx);
        }
        for event in events {
            self.heard(event);
        }
        changed
    }

    /// Draws another view from now on.
    fn show(&mut self, view: View, tx: &mut Tx) {
        let was_there = self.thread().is_some();
        self.show_at_once(view);
        if !was_there && self.thread().is_some() {
            // A thread that opens is there at once, at its end.
            tx.settle();
            tx.scroll_to_bottom_instant(SCROLL);
        }
        if self.selected.is_none()
            && let Some(first) = self.view.shell.threads.first()
        {
            let first = first.id.clone();
            self.open_thread(&first);
        }
    }

    /// [`Main::show`] before there is a window.
    pub fn show_at_once(&mut self, view: View) {
        self.view = view;
        self.settle_requests();
        self.refold();
    }

    /// The chosen thread, once it is loaded or known to be unreadable.
    #[must_use]
    pub fn thread(&self) -> Option<&ThreadView> {
        let thread = self.view.thread.as_deref()?;
        let is_chosen = Some(&thread.id) == self.selected.as_ref();
        (is_chosen && (thread.loaded || thread.problem.is_some())).then_some(thread)
    }

    /// What happened once on the server.
    pub fn heard(&mut self, event: Event) {
        match event {
            Event::NotSent {
                thread,
                message,
                reason,
            } => {
                self.notice = Some(format!("Not sent. {reason}"));
                self.field.give_back(&thread, message.pictures);
                self.put_back(&thread, message.text);
            }
            Event::Failed { reason } => self.notice = Some(reason),
            Event::NotAnswered {
                thread,
                request,
                feedback,
                reason,
            } => {
                if let Some(card) = self.cards.get_mut(&request) {
                    card.responding = false;
                    card.error = Some(reason.clone());
                }
                if let Some(ask) = self.asks.get_mut(&request) {
                    ask.responding = false;
                    ask.error = Some(reason.clone());
                }
                if let Some(text) = feedback {
                    self.notice = Some(format!("Not sent. {reason}"));
                    self.put_back(&thread, text);
                }
                self.refold();
            }
        }
    }

    fn refold(&mut self) {
        let asks = { self.thread_row() }.is_some_and(|row| row.state == ThreadState::NeedsInput);
        let thread = self.thread();
        let rows = thread.map_or_else(Vec::new, |thread| rows(thread, &self.open, asks));
        self.revision += 1;
        let revision = self.revision;
        let mut before = std::mem::take(&mut self.rows);
        // Rows are the same up to where something changed; after that, look by key.
        let mut later: Option<HashMap<String, Entry>> = None;
        let entries = rows.into_iter().enumerate().map(|(index, row)| {
            let aside = self.aside(&row);
            let same_entry = |old: &Entry| same(&old.row, &row) && old.aside == aside;
            let old = match &mut later {
                None if before.get(index).is_some_and(same_entry) => Some(before[index].version),
                None => {
                    let rest = before.split_off(index.min(before.len()));
                    let rest = rest.into_iter().map(|old| (old.row.key().to_owned(), old));
                    later = Some(rest.collect());
                    None
                }
                Some(_) => None,
            };
            let old = old.or_else(|| {
                let old = later.as_ref()?.get(row.key())?;
                same_entry(old).then_some(old.version)
            });
            Entry {
                version: old.unwrap_or(revision),
                row,
                aside,
            }
        });
        self.rows = entries.collect();
    }

    fn aside(&self, row: &Row) -> Aside {
        let mut aside = Aside::default();
        let (Row::Item(item) | Row::Member(item)) = row else {
            return aside;
        };
        let detail = |item: &str| self.view.details.get(item).cloned();
        match &item.kind {
            Kind::Tool(_) if self.open.contains(&item.id) => {
                aside.details = vec![detail(&item.id)];
                aside.whole = { self.open.iter() }
                    .any(|key| key.strip_prefix(WHOLE) == Some(item.id.as_str()));
            }
            Kind::Approval(approval) if approval.waiting.pending => {
                aside.card = { self.cards.get(&approval.request) }
                    .cloned()
                    .unwrap_or_default();
                if aside.card.diff {
                    let files = approval.files.iter();
                    aside.details = files.map(|file| detail(&file.item)).collect();
                }
            }
            _ => {}
        }
        aside
    }

    #[must_use]
    pub fn thread_id(&self) -> Option<&str> {
        self.selected.as_deref()
    }

    /// The open thread as the sidebar lists it.
    #[must_use]
    pub fn thread_row(&self) -> Option<&ThreadRow> {
        let row = self.view.shell.thread(self.thread_id()?)?;
        Some(row)
    }

    /// When the open thread's running turn began, unless it waits for the user.
    #[must_use]
    pub fn works_since(&self) -> Option<Millis> {
        let turn = |entry: &Entry| match entry.row {
            Row::Working { since, paused } => Some(since.filter(|_| paused.is_none())),
            _ => None,
        };
        self.rows.iter().rev().find_map(turn)?
    }

    #[must_use]
    pub fn is_running(&self) -> bool {
        let listed = self.thread_row().is_some_and(|row| row.state.is_running());
        let working = |entry: &Entry| matches!(entry.row, Row::Working { .. });
        listed || self.rows.iter().rev().any(working)
    }

    pub fn open_thread(&mut self, id: &str) {
        if self.thread_id() == Some(id) {
            return;
        }
        self.actions_open = false;
        self.action_form = None;
        if let Some(left) = &self.selected {
            self.past.push(left.clone());
            self.ahead.clear();
        }
        self.switch(id);
    }

    /// Whether there is a thread to go back to, or forward again.
    #[must_use]
    pub fn can_go(&self, back: bool) -> bool {
        let there = if back { &self.past } else { &self.ahead };
        there
            .iter()
            .any(|id| Some(id.as_str()) != self.thread_id() && self.view.shell.thread(id).is_some())
    }

    /// To the thread that was open before, or the one gone back from.
    pub fn go(&mut self, back: bool) {
        loop {
            let from = if back {
                &mut self.past
            } else {
                &mut self.ahead
            };
            let Some(id) = from.pop() else { return };
            // Threads can have been removed since.
            if Some(id.as_str()) == self.thread_id() || self.view.shell.thread(&id).is_none() {
                continue;
            }
            if let Some(left) = self.selected.clone() {
                let to = if back {
                    &mut self.ahead
                } else {
                    &mut self.past
                };
                to.push(left);
            }
            self.switch(&id);
            return;
        }
    }

    fn switch(&mut self, id: &str) {
        // The field holds an answer: keep it with its question and take the message back.
        self.park();
        let draft = self.draft.text.to_string();
        if let Some(old) = self.selected.take()
            && !draft.is_empty()
        {
            self.drafts.insert(old, draft);
        }
        self.draft
            .replace_text(self.drafts.remove(id).unwrap_or_default());
        self.notice = None;
        self.open.clear();
        self.cards.clear();
        self.advance_at = None;
        self.selected = Some(id.to_owned());
        self.settle_requests();
        self.refold();
        self.act(Action::Open(Some(id.to_owned())));
    }

    /// What the button beside the field does: the next question, or the message.
    /// Puts a message that did not arrive back into its thread's field.
    fn put_back(&mut self, thread: &str, text: String) {
        if self.thread_id() != Some(thread) {
            self.drafts.insert(thread.to_owned(), text);
        } else if self.draft.text.is_empty() {
            self.draft.replace_text(text);
        } else {
            // What was typed since stays.
            let both = format!("{text}\n\n{}", self.draft.text);
            self.draft.replace_text(both);
        }
    }

    pub fn send(&mut self, tx: &mut Tx) {
        self.send_as(tx, false);
    }

    /// `queue` has the message wait for the running turn to end.
    pub fn send_as(&mut self, tx: &mut Tx, queue: bool) {
        if self.asking.is_some() {
            self.advance();
            return;
        }
        let text = self.draft.text.trim().to_owned();
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        if text.is_empty() && self.pictures().is_empty() {
            return;
        }
        // Another `TextEdit` would lose the keyboard's focus.
        self.draft.replace_text("");
        self.notice = None;
        tx.scroll_to_bottom(SCROLL);
        // A message while approvals wait declines them, as in the web app.
        let waiting: Vec<(String, Reply)> = self
            .approvals()
            .filter(|approval| approval.waiting.reply != Reply::Lost)
            .map(|approval| (approval.request.clone(), approval.waiting.reply))
            .collect();
        if let Some((request, Reply::LiveFeedback)) = waiting.first()
            && self.pictures().is_empty()
        {
            let request = request.clone();
            self.decide_with(&request, Decision::Decline, Some(text));
            return;
        }
        for (request, _) in waiting {
            self.decide(&request, Decision::Decline);
        }
        let row = self.view.shell.thread(&thread).cloned();
        let (model, access) = self.field.changes(row.as_deref());
        let message = Outgoing {
            text,
            queue,
            pictures: self.field.take(&thread),
            model,
            access,
        };
        self.act(Action::Send { thread, message });
    }

    /// The approvals of the open thread that wait.
    pub fn approvals(&self) -> impl Iterator<Item = &Approval> {
        let items = self.thread().into_iter().flat_map(|thread| &*thread.items);
        items.filter_map(|item| match &item.kind {
            Kind::Approval(approval) if approval.waiting.pending => Some(approval),
            _ => None,
        })
    }

    pub fn decide(&mut self, request: &str, decision: Decision) {
        self.decide_with(request, decision, None);
    }

    fn decide_with(&mut self, request: &str, decision: Decision, feedback: Option<String>) {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        let card = self.cards.entry(request.to_owned()).or_default();
        if card.responding {
            return;
        }
        card.responding = true;
        card.error = None;
        self.act(Action::Decide {
            thread,
            request: request.to_owned(),
            decision,
            feedback,
        });
        self.refold();
    }

    /// Changes the card of an approval.
    pub fn card(&mut self, request: &str, change: impl FnOnce(&mut Card)) {
        change(self.cards.entry(request.to_owned()).or_default());
        self.refold();
    }

    /// Shows or hides what a change would do.
    pub fn review(&mut self, request: &str) {
        let files: Vec<String> = self
            .approvals()
            .filter(|approval| approval.request == request)
            .flat_map(|approval| approval.files.iter().map(|file| file.item.clone()))
            .collect();
        let card = self.cards.entry(request.to_owned()).or_default();
        card.diff = !card.diff;
        let open = card.diff;
        for item in files {
            // A row of the change that is open keeps what it has.
            if open || !self.open.contains(&item) {
                self.act(Action::Details { item, open });
            }
        }
        self.refold();
    }

    /// The question that waits, the first if there are several.
    #[must_use]
    pub fn question(&self) -> Option<&Asked> {
        let items = self.thread().into_iter().flat_map(|thread| &*thread.items);
        items
            .filter_map(|item| match &item.kind {
                Kind::Question(asked) if asked.waiting.pending => Some(asked),
                _ => None,
            })
            .min_by_key(|asked| asked.waiting.since)
    }

    #[must_use]
    pub fn ask(&self) -> Option<&Ask> {
        self.asks.get(&self.asking.as_ref()?.request)
    }

    /// The answer to the current question, with what is in the field.
    #[must_use]
    pub fn answer(&self) -> Option<Answer> {
        let (asked, ask) = (self.question()?, self.ask()?);
        let question = asked.questions.get(ask.index)?;
        let mut answer = ask.answers.get(&question.id).cloned().unwrap_or_default();
        self.draft.text.clone_into(&mut answer.custom);
        Some(answer)
    }

    /// The current question's answer goes from the field to the question, or back.
    fn store_field(&mut self) {
        let Some(answer) = self.answer() else { return };
        let Some(id) = self.current_question() else {
            return;
        };
        if let Some(ask) = self.ask_mut() {
            ask.answers.insert(id, answer);
        }
    }

    fn current_question(&self) -> Option<String> {
        let (asked, ask) = (self.question()?, self.ask()?);
        asked.questions.get(ask.index).map(|one| one.id.clone())
    }

    fn ask_mut(&mut self) -> Option<&mut Ask> {
        self.asks.get_mut(&self.asking.as_ref()?.request)
    }

    /// The field shows what was typed for the current question.
    fn load_field(&mut self) {
        let id = self.current_question();
        let typed = id.and_then(|id| self.ask()?.answers.get(&id).map(|one| one.custom.clone()));
        self.draft.replace_text(typed.unwrap_or_default());
    }

    /// A click on a choice. One of one choice goes on by itself, at `now` and a little.
    pub fn pick(&mut self, value: &str, now: Millis) {
        let (Some(asked), Some(mut answer)) = (self.question(), self.answer()) else {
            return;
        };
        let Some(ask) = self.ask() else { return };
        let Some(question) = asked.questions.get(ask.index) else {
            return;
        };
        if ask.responding {
            return;
        }
        requests::toggle(question, &mut answer, value);
        let id = question.id.clone();
        let one = question.multi_select != Some(true);
        if let Some(ask) = self.ask_mut() {
            ask.answers.insert(id, answer);
        }
        self.draft.replace_text("");
        self.advance_at = one.then_some(now + ADVANCE_AFTER);
    }

    /// To the next question, or sends the answers after the last one.
    pub fn advance(&mut self) {
        self.advance_at = None;
        let (Some(asked), Some(answer), Some(ask)) = (self.question(), self.answer(), self.ask())
        else {
            return;
        };
        let Some(question) = asked.questions.get(ask.index) else {
            return;
        };
        if ask.responding || requests::answer_of(question, &answer).is_none() {
            return;
        }
        let (request, last) = (
            asked.request.clone(),
            ask.index + 1 >= asked.questions.len(),
        );
        self.store_field();
        if !last {
            if let Some(ask) = self.ask_mut() {
                ask.index += 1;
            }
            self.load_field();
            return;
        }
        let answers = { self.question() }.zip(self.ask());
        let Some(answers) =
            answers.and_then(|(asked, ask)| requests::answers(&asked.questions, &ask.answers))
        else {
            return;
        };
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        if let Some(ask) = self.ask_mut() {
            ask.responding = true;
            ask.error = None;
        }
        self.act(Action::Answer {
            thread,
            request,
            answers,
        });
    }

    pub fn previous(&mut self) {
        self.advance_at = None;
        self.store_field();
        if let Some(ask) = self.ask_mut() {
            ask.index = ask.index.saturating_sub(1);
        }
        self.load_field();
    }

    /// Takes the question away without an answer.
    pub fn dismiss(&mut self) {
        let Some(request) = self.asking.as_ref().map(|asking| asking.request.clone()) else {
            return;
        };
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        let Some(ask) = self.ask_mut() else { return };
        if ask.responding {
            return;
        }
        ask.responding = true;
        ask.error = None;
        self.act(Action::Dismiss { thread, request });
    }

    /// Hides or shows the question and its choices.
    pub fn collapse(&mut self) {
        if let Some(ask) = self.ask_mut() {
            ask.collapsed = !ask.collapsed;
        }
    }

    /// Gives the field back to the message.
    fn park(&mut self) {
        self.store_field();
        if let Some(asking) = self.asking.take() {
            self.draft.replace_text(asking.kept);
        }
    }

    /// Looks at what waits now: the field belongs to the first question, and what was done on a card
    /// or a question that no longer waits is forgotten.
    fn settle_requests(&mut self) {
        let Some(thread) = self.thread() else {
            return;
        };
        let thread = thread.id.clone();
        let waiting: HashSet<String> = self
            .approvals()
            .map(|approval| approval.request.clone())
            .collect();
        self.cards.retain(|request, _| waiting.contains(request));
        let asked = self.question().map(|asked| asked.request.clone());
        if self.asking.as_ref().map(|asking| &asking.request) != asked.as_ref() {
            self.advance_at = None;
            self.leave_question();
            if let Some(request) = asked {
                let ask = self.asks.entry(request.clone()).or_insert_with(|| Ask {
                    thread: thread.clone(),
                    ..Ask::default()
                });
                ask.collapsed = false;
                let kept = self.draft.text.to_string();
                self.asking = Some(Asking { request, kept });
                self.load_field();
            }
        }
        // Questions that went while this thread was not open.
        let items = self.thread().into_iter().flat_map(|thread| &*thread.items);
        let pending: HashSet<String> = items
            .filter_map(|item| match &item.kind {
                Kind::Question(asked) if asked.waiting.pending => Some(asked.request.clone()),
                _ => None,
            })
            .collect();
        let gone: Vec<String> = { self.asks.iter() }
            .filter(|(request, ask)| ask.thread == thread && !pending.contains(*request))
            .map(|(request, _)| request.clone())
            .collect();
        for request in gone {
            self.forget_ask(&request);
        }
    }

    /// The question in the field went away: it was answered, here or somewhere else.
    fn leave_question(&mut self) {
        let Some(asking) = self.asking.take() else {
            return;
        };
        let typed = self.draft.text.to_string();
        self.draft.replace_text(asking.kept);
        // What was typed for an answer that was not sent from here is not lost.
        if self
            .asks
            .get(&asking.request)
            .is_some_and(|ask| !ask.responding)
        {
            self.append_to_draft(&typed);
        }
        self.asks.remove(&asking.request);
    }

    fn forget_ask(&mut self, request: &str) {
        let Some(ask) = self.asks.remove(request) else {
            return;
        };
        if ask.responding {
            return;
        }
        let typed = { ask.answers.values() }.map(|answer| answer.custom.trim());
        let typed: Vec<&str> = typed.filter(|text| !text.is_empty()).collect();
        self.append_to_draft(&typed.join("\n\n"));
    }

    fn append_to_draft(&mut self, typed: &str) {
        if typed.trim().is_empty() {
            return;
        }
        let draft = self.draft.text.trim_end().to_owned();
        self.draft.replace_text(if draft.is_empty() {
            typed.to_owned()
        } else {
            format!("{draft}\n\n{typed}")
        });
    }

    pub fn stop(&mut self) {
        if let Some(thread) = self.thread_id().map(str::to_owned) {
            self.act(Action::Stop { thread });
        }
    }

    /// Opens or closes a fold or a tool call.
    pub fn toggle(&mut self, key: &str) {
        let open = !self.open.remove(key);
        if open {
            self.open.insert(key.to_owned());
        }
        let is_tool = |entry: &Entry| {
            entry.row.key() == key
                && matches!(&entry.row, Row::Item(item) | Row::Member(item)
                    if matches!(item.kind, Kind::Tool(_)))
        };
        if self.rows.iter().any(is_tool) {
            let item = key.to_owned();
            self.act(Action::Details { item, open });
        }
        self.refold();
        // A tool's row is the same row, drawn in another way.
        if let Some(entry) = { self.rows.iter_mut() }.find(|entry| entry.row.key() == key) {
            entry.version = self.revision;
        }
    }

    /// True when it asked for them.
    pub fn load_older(&mut self) -> bool {
        let older = self.thread().map(|thread| thread.older);
        let asks = matches!(older, Some(Older::More | Older::Failed));
        if asks {
            self.act(Action::LoadOlder);
        }
        asks
    }
}

/// Without comparing texts: an item that did not change is the same `Arc`.
fn same(old: &Row, new: &Row) -> bool {
    match (old, new) {
        (Row::Item(old), Row::Item(new))
        | (Row::Answer(old), Row::Answer(new))
        | (Row::Member(old), Row::Member(new)) => Arc::ptr_eq(old, new),
        (old, new) => old == new,
    }
}

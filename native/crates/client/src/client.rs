//! One server, on a thread of its own. The caller sends [`Action`]s and reads the newest [`View`];
//! nothing it calls waits for the network.
//!
//! What the server says is folded here and published as an immutable [`View`]. A reader that is slow
//! misses the views in between, never the last one.

mod act;
mod calls;
mod details;
mod direct;
mod early;
mod found;
mod kept;
mod learned;
mod opened;
mod outbox;
mod posted;
mod receive;
mod run;
mod signs;
mod silence;
mod wake;
mod ways;

use calls::Followed;
pub use calls::{Call, Follow, NOT_CONNECTED, NOT_REACHED, NOT_SENT_LATE, News, STALLED};
use opened::Opened;
pub use opened::{Beside, Brought};
use outbox::{Outbox, Wrote};
use run::Run;
pub use run::{RunView, Script};
pub use signs::Signs;
use silence::{Doubt, Spares};
pub use wake::Wake;
use wake::{LOOK_EVERY, Wakes};
pub use ways::InUse;
#[cfg(feature = "testing")]
pub use ways::tailscale_has;
use ways::{Came, Ways};

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use futures_util::StreamExt as _;
use futures_util::stream::SplitStream;
use serde_json::value::RawValue;
use serde_json::{Map, Value, json};
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::{Error as SocketError, Message as Frame};

use crate::access;
use crate::answering::{Answering, Attached};
use crate::attached::{Decoder, File, Source};
use crate::browser::door::Door;
use crate::browser::host::Host;
use crate::browser::stream::{Seen, Watch, Watches};
use crate::catalog::{self, Catalog};
use crate::commands;
use crate::connect;
use crate::connection::{self, Effect, State, WayOut, step};
use crate::details_card::forward::{self, Forward};
use crate::devices::screen::{self, Screen};
use crate::dictation;
use crate::failure::Failure;
use crate::http::{self, HttpError};
use crate::keys::{Gate, Keys, Landed, Route, Socket, Unopened};
use crate::offline::{Keeper, Kept};
use crate::output::Detail;
use crate::read_aloud;
use crate::requests::Decision;
use crate::routes::{FoundWays, Tried};
use crate::rpc::{Conversation, Message, Received, Refusal, RequestId};
use crate::send::{Outgoing, Sending};
use crate::shell::{ShellFold, ShellView};
use crate::snapshot;
use crate::store::{Session, Store};
use crate::thread::{Gap, ThreadFold, ThreadView};
use crate::threads::Ref;
use crate::time::Millis;
use crate::transport::Trust;
use crate::unloaded::{self, Unloaded};
use crate::vcs::{self, Changes};
use crate::wire::{HistoryPage, ShellItem, ThreadItem, VcsEvent};
use details::Details;

/// As long as upstream waits for a message to be taken.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(60);
/// Upstream gives the pictures of a message no time limit: a slow link takes what it takes, and a
/// lost connection ends the wait.
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(24 * 60 * 60);
const UPLOAD: &str = "assets.persistChatAttachments";

/// The words of an [`Action::Tell`]. They may be a sign-in: `Debug` never shows a password.
#[derive(Clone)]
pub struct Told(pub String);

impl From<String> for Told {
    fn from(words: String) -> Self {
        Self(words)
    }
}

impl std::ops::Deref for Told {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Told {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match serde_json::from_str::<serde_json::Value>(&self.0) {
            Ok(mut said) if said.get("password").is_some() => {
                said["password"] = "…".into();
                said.to_string().fmt(f)
            }
            _ => self.0.fmt(f),
        }
    }
}

/// What the user does.
#[derive(Clone, Debug)]
pub enum Action {
    /// Write what the copy on this computer waits to write, and say when it is done.
    Keep(std::sync::mpsc::Sender<()>),
    /// Shows a thread, or none.
    Open(Option<String>),
    /// All threads that are on the screen: they are followed too, in [`View::beside`].
    OnScreen(Vec<String>),
    /// All folders on the screen that are no thread's yet, those of the pages of new threads:
    /// their checkouts are followed too, each folder once, in [`View::folders`].
    Folders(Vec<String>),
    /// Threads that may be opened next: they are loaded, and followed in [`View::beside`] until
    /// they are named no longer. Their folders are not.
    Ahead(Vec<String>),
    /// Sends a message to a thread.
    Send {
        thread: String,
        message: Outgoing,
    },
    /// Lists the branches of a folder.
    Branches {
        cwd: String,
    },
    /// Checks a branch out in the thread's folder.
    Switch {
        thread: String,
        cwd: String,
        branch: String,
    },
    /// Takes a queued message away, or puts it into the turn `into`.
    Queued {
        thread: String,
        run: String,
        into: Option<String>,
    },
    /// Stops what runs in a thread.
    Stop {
        thread: String,
    },
    /// Runs a project action in a terminal in the thread's folder.
    Run(Script),
    /// Puts the terminal of the action away.
    CloseRun,
    /// The server's answer to `orchestration.getThreadFamily` of `thread`: the list takes the
    /// idle subagents it names. `list` is [`ShellView::lists`] as it was asked.
    HoldFamily {
        thread: String,
        list: u64,
        answer: Value,
    },
    /// Loads the turns before those of the open thread.
    LoadOlder,
    /// [`Action::LoadOlder`] of a thread that may be another one.
    LoadOlderOf(String),
    /// The client ends. What it sent and the server did not confirm comes back as events.
    Close,
    /// Connects now instead of later, as the person wants it: what was held against a way does not
    /// count any more, and the Keychain may ask them again.
    RetryNow,
    /// Connects now instead of later, and nobody asked for that: the server is shown again, or can be
    /// reached again. Not where the Keychain would have to be asked again for it.
    Reach,
    /// The ways to the server are these now, in the order they are tried. The connection stays,
    /// unless it was over one that went, and goes over to a better one that works. Without any the
    /// server keeps those it has.
    Ways(Vec<Route>),
    /// The person has put the ways in this order, those that the server told itself among them. The
    /// client may not be told of all of them yet. The next start goes by it, and not by the way that
    /// worked last.
    NewOrder(Vec<String>),
    /// The person lets the addresses of [`Unencrypted`] be used for this server, or no longer. What
    /// is connected over one ends then.
    AllowUnencrypted(bool),
    /// The person takes this address away, which the server told over SSH, or has it back.
    UseFound {
        origin: String,
        yes: bool,
    },
    /// Pairs this device directly with this address of [`View::found`], over the connection that is up
    /// ([`InUse::pairs`]). Where that does not work an [`Event::FailedAt`] says why.
    PairDirectly(String),
    /// Takes such a pairing away.
    Unpair(String),
    /// The connection may be dead, or a server that was not there may be.
    Wake(Wake),
    /// Nobody sees the app any more, or somebody does again. Until it is told, somebody does.
    Hidden(bool),
    /// A row of the open thread was opened or closed. While it is open, what the server left out of
    /// its item is in [`View::details`].
    Details {
        item: String,
        open: bool,
    },
    /// [`Action::Details`] of a thread that may be another one.
    DetailsOf {
        thread: String,
        item: String,
        open: bool,
    },
    /// Answers an approval. `feedback` goes to the agent with a refusal, if its request takes one.
    Decide {
        thread: String,
        request: String,
        decision: Decision,
        feedback: Option<String>,
    },
    /// Answers the questions of a request.
    Answer {
        thread: String,
        request: String,
        answers: Map<String, Value>,
        /// Pictures and files, by the question's id.
        attached: BTreeMap<String, Attached>,
    },
    /// Takes a question away without answering it.
    Dismiss {
        thread: String,
        request: String,
    },
    /// Any other request, on the socket or to a route ([`Call::is_posted`]). Its answer is an
    /// [`Event::Answered`] with the same number.
    Call {
        number: u64,
        call: Call,
    },
    /// Any other stream. What it brings are [`Event::Streamed`] with the same number.
    Follow {
        number: u64,
        follow: Follow,
    },
    Unfollow {
        number: u64,
    },
    /// A file of a preview tab, or one of a message that is saved. Answered by an [`Event::Answered`].
    BrowserFile {
        number: u64,
        job: crate::browser_files::Job,
    },
    /// Gets a file and makes its pixels. Answered by an [`Event::Fetched`].
    Fetch {
        number: u64,
        source: Source,
        decode: Decoder,
    },
    /// The person started the video or sound that is played from this address
    /// ([`Played::address`](crate::media_relay::Played::address)): the rest of it is got ahead, as
    /// long as `open` is there.
    PlayOn {
        address: String,
        open: std::sync::Weak<()>,
    },
    /// Sends a file to the path the server gave for it. Answered by an [`Event::Answered`].
    Upload {
        number: u64,
        path: String,
        mime: &'static str,
        bytes: Arc<[u8]>,
    },
    /// Writes a file that is downloaded. Answered by an [`Event::Answered`] with its path.
    Save {
        number: u64,
        folder: PathBuf,
        name: String,
        bytes: Arc<[u8]>,
        /// In place of a file of this name: the person was asked about it. Else beside it.
        over: bool,
    },
    /// Takes a picture of a window ([`crate::snapshot`]). Answered by an [`Event::Answered`].
    SnapShot {
        number: u64,
        desktop: Arc<dyn snapshot::Desktop>,
        ask: snapshot::Ask,
        captured_at: String,
    },
    /// Dictation. What it hears are [`Event::Voice`].
    Voice(dictation::Ask),
    /// Reading aloud. What it hears are [`Event::ReadAloud`].
    ReadAloud(read_aloud::Ask),
    /// Watches a tab of the preview browser. What it says are [`Event::Seen`] with the same number.
    Watch {
        number: u64,
        watch: Watch,
    },
    /// A request about who has access. Answered by an [`Event::Access`].
    Access {
        number: u64,
        ask: access::Ask,
    },
    /// About the link of this machine with the person's Talia Connect account. Heard by
    /// [`Event::Connect`]s, also when the connection is gone by then.
    Connect {
        number: u64,
        ask: connect::Ask,
    },
    /// Sends input to what an [`Action::Watch`] watches.
    Tell {
        number: u64,
        message: Told,
    },
    Unwatch {
        number: u64,
    },
    /// Follows something of a device hub. It is told as [`Event::Seen`] and given up by
    /// [`Action::Unwatch`].
    DeviceHub {
        number: u64,
        follow: crate::devices::hub::Follow,
    },
    /// Watches a device's screen. It is told and given up as a tab of the browser is.
    Screen {
        number: u64,
        screen: Screen,
    },
    /// A port of the server's machine on this one. It is told and given up as a tab of the
    /// browser is.
    Forward {
        number: u64,
        forward: Forward,
    },
    /// The way of a browser's tabs to `localhost` of the server's machine. It says
    /// [`Seen::Open`] once it is there and [`Seen::Over`] when it ended by itself.
    Door {
        number: u64,
        door: Door,
    },
    /// This app draws the tabs of the server on this computer. It says [`Seen::Open`] while the
    /// server takes it for that, and is given up as a tab is.
    Host {
        number: u64,
        host: Host,
    },
}

/// What happened once, as opposed to what is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// The text did not arrive and belongs back into the message field.
    NotSent {
        thread: String,
        message: Outgoing,
        reason: String,
        /// The server may have the message all the same.
        maybe_arrived: bool,
    },
    /// The server has taken the message. A thread shows it from `sequence` on.
    Sent {
        thread: String,
        message: Outgoing,
        sequence: i64,
    },
    /// Something else the user asked for did not work.
    Failed { reason: String },
    /// The same, where there are words for what it was.
    FailedAt { title: &'static str, reason: String },
    /// The server has taken the answer to an approval or a question, or that it was dismissed.
    Taken { request: String },
    /// An approval or a question did not take its answer, and can be answered again. `feedback` is a
    /// text that belongs back into the message field.
    NotAnswered {
        thread: String,
        request: String,
        feedback: Option<String>,
        reason: String,
        /// The server may have the answer all the same.
        maybe_arrived: bool,
    },
    /// The offer that comes next, as the answer to a [`crate::linked::PAIR`], had an address or a code
    /// that are not taken over the way in use. They are not in it.
    OfferWithheld,
    /// The answer to an [`Action::Call`].
    Answered {
        number: u64,
        answer: Result<Value, Refusal>,
    },
    /// Of an [`Action::Follow`].
    Streamed { number: u64, news: News },
    /// What this computer kept of the server's configuration ([`crate::settings::SUBSCRIBE`]), for
    /// drawing until the server says it. It has only what rows of the list are drawn with.
    KeptConfig(Value),
    /// This computer kept none of it: until the server says it, nothing is known of it.
    NoKeptConfig,
    /// Of an [`Action::Watch`].
    Seen { number: u64, seen: Seen },
    /// The answer to an [`Action::Access`].
    Access {
        number: u64,
        answer: Result<access::Reply, Refusal>,
    },
    /// The server is reached with the token of the new pairing that [`Action::Ways`] gave for the way
    /// in use, and the one before is not used any more. The connection may never have been away.
    PairedAnew,
    /// Of an [`Action::Connect`].
    Connect { number: u64, heard: connect::Heard },
    /// The answer to an [`Action::Fetch`]. A refusal with [`NOT_REACHED`] can be tried again.
    Fetched {
        number: u64,
        file: Result<File, Refusal>,
    },
    /// Of an [`Action::Voice`].
    Voice {
        number: u64,
        heard: dictation::Heard,
    },
    /// Of an [`Action::ReadAloud`].
    ReadAloud {
        number: u64,
        heard: read_aloud::Heard,
    },
}

/// All there is to draw.
#[derive(Clone, Debug)]
pub struct View {
    pub connection: State,
    /// While it waits: how long from when this was said until it tries again.
    pub retry_in: Duration,
    /// None before the first connection.
    pub way: Option<InUse>,
    /// The addresses that the server told itself, which are ways to it as well.
    pub found: Arc<FoundWays>,
    /// The one of them that this device is being paired with directly.
    pub pairing: Option<Arc<str>>,
    pub unencrypted: Unencrypted,
    pub shell: Arc<ShellView>,
    /// The open thread.
    pub thread: Option<Arc<ThreadView>>,
    /// The threads that are shown beside it, by id.
    pub beside: Arc<HashMap<String, Beside>>,
    /// The lines changed in the open thread's checkout, when it is a repository.
    pub changes: Option<Changes>,
    /// The server has said that the open thread's folder is in no repository. False while that is
    /// not known.
    pub no_repository: bool,
    /// The lines changed in the folders of [`Action::Folders`], by folder, as far as they are
    /// known and each is a repository.
    pub folders: Arc<HashMap<String, Changes>>,
    /// The project action that was run last, and what its terminal shows.
    pub run: Option<Arc<RunView>>,
    /// Of the rows that are open, by item.
    pub details: Arc<HashMap<String, Arc<Detail>>>,
    /// What a message can be run with. The app fills it from the configuration it follows.
    pub catalog: Arc<Catalog>,
    /// The branches last asked for, and of which folder.
    pub branches: Arc<(String, Vec<Ref>)>,
    pub brought: Brought,
}

impl View {
    /// The thread `id`, where it is the open one or shown beside it.
    #[must_use]
    pub fn thread_shown(&self, id: &str) -> Option<&ThreadView> {
        let open = self.thread.as_deref().filter(|thread| thread.id == id);
        open.or_else(|| self.beside.get(id).map(|beside| &*beside.thread))
    }
}

/// How it is with the addresses at home that the server told itself and that nothing encrypts
/// ([`crate::routes::Found::asks`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Unencrypted {
    /// The person said yes: they are ways as the others. Else nothing goes there but the question
    /// who it is.
    pub allowed: bool,
    /// The one where the server answers, and which would come before the way in use: a yes would
    /// change something here. A name led home then.
    pub answers: Option<Arc<str>>,
}

pub struct Client {
    actions: mpsc::UnboundedSender<Action>,
    view: watch::Receiver<View>,
    events: mpsc::UnboundedReceiver<Event>,
    signs: Signs,
}

impl Client {
    /// Connects, and stays connected until it is dropped. `wake` is called from another thread
    /// whenever there is something new to read.
    ///
    /// # Errors
    /// When the system gives no thread.
    pub fn start(
        session: Session,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> std::io::Result<Self> {
        Self::launch(session, Trust::default(), None, wake)
    }

    /// [`Client::start`] with a server that can be reached in several ways, given in the order they
    /// are tried. A way over the person's account ends with their sign-in. With `kept`, what is
    /// saved of the server, there is a copy as with [`Client::start_keeping`].
    ///
    /// # Errors
    /// As [`Client::start`].
    pub fn start_over(
        first: Route,
        others: Vec<Route>,
        kept: Option<(&Session, Store)>,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> std::io::Result<Self> {
        let kept = kept.map(|(session, store)| Keeper::new(store, session));
        Self::launch_by(Gate::by(first, others, Trust::default()), kept, wake)
    }

    /// [`Client::start`], keeping a copy of the list and the opened threads beside the sessions of
    /// `store`, which is shown until the server has spoken. See [`crate::offline`].
    ///
    /// # Errors
    /// As [`Client::start`].
    pub fn start_keeping(
        session: Session,
        store: Store,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> std::io::Result<Self> {
        Self::launch(session, Trust::default(), Some(store), wake)
    }

    /// [`Client::start`] with a certificate of a test's own.
    ///
    /// # Errors
    /// As [`Client::start`].
    #[cfg(feature = "testing")]
    pub fn start_trusting(
        session: Session,
        trust: Trust,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> std::io::Result<Self> {
        Self::launch(session, trust, None, wake)
    }

    fn launch(
        session: Session,
        trust: Trust,
        store: Option<Store>,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> std::io::Result<Self> {
        let kept = store.map(|store| Keeper::new(store, &session));
        let saved = session.origin.clone();
        let gate = Gate::by(Route::paired(&saved, session), Vec::new(), trust);
        Self::launch_by(gate, kept, wake)
    }

    pub(crate) fn launch_by(
        gate: Gate,
        kept: Option<Keeper>,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> std::io::Result<Self> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let (client, worker) = Self::with_worker(gate, kept, wake);
        // Nobody waits for the thread: it ends by itself once the client is gone, and whoever
        // drops the client may be the thread that draws.
        std::thread::Builder::new()
            .name("talia-client".to_owned())
            .spawn(move || {
                runtime.block_on(worker.run());
                // Dropping the runtime would wait for a name lookup that is still under way.
                runtime.shutdown_background();
            })?;
        Ok(client)
    }

    /// In the runtime of a test, whose time it goes by. `tailscale`: the numbers that Tailscale gave
    /// this computer.
    #[cfg(test)]
    pub(crate) fn launch_here(
        gate: Gate,
        tailscale: impl Fn() -> Vec<std::net::IpAddr> + Send + 'static,
    ) -> Self {
        let (client, mut worker) = Self::with_worker(gate, None, || {});
        worker.ways.tailscale.numbers = Box::new(tailscale);
        tokio::task::spawn_local(worker.run());
        client
    }

    fn with_worker(
        gate: Gate,
        kept: Option<Keeper>,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> (Self, Worker) {
        let (actions, inbox) = mpsc::unbounded_channel();
        let (publisher, view) = watch::channel(View {
            connection: State::START,
            retry_in: Duration::ZERO,
            way: None,
            found: Arc::default(),
            pairing: None,
            unencrypted: Unencrypted::default(),
            shell: Arc::default(),
            thread: None,
            beside: Arc::default(),
            changes: None,
            no_repository: false,
            folders: Arc::default(),
            run: None,
            details: Arc::default(),
            catalog: Arc::default(),
            branches: Arc::default(),
            brought: Brought::default(),
        });
        let (outbox, events) = mpsc::unbounded_channel();
        let signs = Signs::default();
        let worker = Worker {
            gate,
            wake: Arc::new(wake),
            inbox,
            publisher,
            events: outbox,
            state: State::START,
            shell: ShellFold::default(),
            dictation: dictation::Desk::default(),
            reading: read_aloud::Desk::default(),
            relay: Arc::default(),
            front: None,
            watched: Vec::new(),
            ahead: Vec::new(),
            folders: Vec::new(),
            asked_ahead: HashSet::new(),
            brought: 0,
            threads: Vec::new(),
            checkouts: Vec::new(),
            counted: HashMap::new(),
            run: None,
            commands: Vec::new(),
            followed: Vec::new(),
            early: Some(Vec::new()),
            kept,
            watches: Watches::default(),
            wakes: Wakes::default(),
            spares: Spares::default(),
            signs: signs.clone(),
            ways: Ways::default(),
            posting: Arc::default(),
            hurried: false,
            unapproved: 0,
            installation: None,
        };
        let client = Self {
            actions,
            view,
            events,
            signs,
        };
        (client, worker)
    }

    /// Goes on counting whatever becomes of the connection.
    #[must_use]
    pub fn signs(&self) -> Signs {
        self.signs.clone()
    }

    pub fn act(&self, action: Action) {
        // Fails only while the worker ends, and then nobody looks.
        let _ = self.actions.send(action);
    }

    /// The view, if it is another one than at the last call.
    pub fn news(&mut self) -> Option<View> {
        // An error only says that the worker ended; its last view still counts.
        let changed = self.view.has_changed().unwrap_or(false);
        changed.then(|| self.view.borrow_and_update().clone())
    }

    pub fn event(&mut self) -> Option<Event> {
        self.events.try_recv().ok()
    }

    /// Waits for the next event. For tests and scripts.
    pub async fn next_event(&mut self) -> Option<Event> {
        self.events.recv().await
    }

    /// Writes what the copy on this computer waits to write, for the app that closes. The receiver
    /// is disconnected when it is on the disk and what was asked of the server before this has
    /// been written to the connection, and at once when there is no worker.
    pub fn keep_now(&mut self) -> std::sync::mpsc::Receiver<()> {
        let (done, written) = std::sync::mpsc::channel();
        self.act(Action::Keep(done));
        written
    }

    /// Waits for a view that `done` accepts. For tests and scripts.
    pub async fn until(&mut self, done: impl FnMut(&View) -> bool) -> Option<View> {
        self.view.wait_for(done).await.ok().map(|view| view.clone())
    }
}

/// A request without an answer yet. It is sent once, unless it may be asked again.
struct Command {
    method: &'static str,
    payload: serde_json::Value,
    /// Set while it is under way on the open socket.
    request: Option<RequestId>,
    /// When it was.
    sent: Instant,
    deadline: Instant,
    origin: Origin,
    /// Sent again when the socket ended before the answer.
    again: bool,
    /// By the clock on the wall, which a sleeping machine does not stop: a change that may be sent
    /// again is not sent later than this.
    until: Option<SystemTime>,
}

enum Followup {
    Message(Box<Sending>),
    /// The answer whose pictures the server has now, and what it was for.
    Answer(Value, Origin),
    /// The thread and its new branch.
    Branch(String, String),
    /// The terminal of the action with this [`Script::tag`], and the write of its command.
    Opened {
        tag: u64,
        input: Value,
    },
    Diff {
        cwd: String,
        preview: Option<(Option<String>, u64, u64)>,
    },
}

/// What a command was for, to say when it did not work.
enum Origin {
    Branches {
        cwd: String,
    },
    /// The folder was switched; the thread is told next.
    Switch {
        thread: String,
        branch: String,
    },
    /// The thread is told of the branch its folder was switched to.
    Switched,
    /// The terminal of a project action, which is typed into once it is open. The command is
    /// kept here: another action may be run, in the same terminal, before the server answers.
    Terminal {
        tag: u64,
        input: Value,
    },
    /// The command that was typed into it.
    Typed {
        tag: u64,
    },
    /// The diff of a folder's branch against its base.
    Diff {
        cwd: String,
    },
    /// A step of sending a message.
    Message(Box<Sending>),
    /// The pictures of an answer, which goes after them.
    Answer(Box<Answering>),
    /// An answer to an approval or a question.
    Request {
        thread: String,
        request: String,
        feedback: Option<String>,
    },
    /// An [`Action::Call`].
    Called {
        number: u64,
    },
    Other,
}

struct Worker {
    /// The session, and who is given it.
    gate: Gate,
    wake: Arc<dyn Fn() + Send + Sync>,
    inbox: mpsc::UnboundedReceiver<Action>,
    publisher: watch::Sender<View>,
    events: mpsc::UnboundedSender<Event>,
    state: State,
    shell: ShellFold,
    dictation: dictation::Desk,
    reading: read_aloud::Desk,
    /// What the system's player has files of the server's from.
    relay: Arc<crate::media_relay::Relay>,
    /// The open thread.
    front: Option<String>,
    /// The threads that stay followed when another one is opened.
    watched: Vec<String>,
    /// Those that may be opened next.
    ahead: Vec<String>,
    /// The folders followed for their own sake ([`Action::Folders`]).
    folders: Vec<String>,
    /// What was asked for them on this socket.
    asked_ahead: HashSet<RequestId>,
    /// How many bytes came for it, on any.
    brought: u64,
    threads: Vec<Opened>,
    /// The folders of the threads that are followed, and those of `folders`.
    checkouts: Vec<Checkout>,
    /// What the diff of each folder came to last: one that is followed again begins with it.
    counted: HashMap<String, Preview>,
    run: Option<Run>,
    commands: Vec<Command>,
    followed: Vec<Followed>,
    /// What was asked while the first connection was still being made (`early.rs`); none once
    /// that has ended, either way.
    early: Option<Vec<Action>>,
    /// The copy of the list and the opened threads, when one is kept.
    kept: Option<Keeper>,
    watches: Watches,
    wakes: Wakes,
    spares: Spares,
    signs: Signs,
    ways: Ways,
    /// Held by every request beside the socket that is not asked again when that ends.
    posting: Arc<()>,
    /// The last failed attempt was followed by a short wait because of a wake.
    hurried: bool,
    /// How often in a row its owner had not approved this device yet.
    unapproved: u32,
    /// What the server of this connection says of how it was installed.
    installation: Option<Value>,
}

/// The app is gone.
struct Closed;

/// An open socket and the requests on it.
struct Link {
    socket: SplitStream<Socket>,
    out: Outbox,
    conversation: Conversation,
    shell: RequestId,
    heard: Instant,
    /// The server has said something on it.
    proven: bool,
    /// The first request since something was heard.
    asked: Option<Instant>,
    /// A ping is out.
    doubt: Option<Doubt>,
    /// How many wakes there were on it.
    wakes: u64,
    /// It was given up because nothing came any more, and for no other reason.
    fell_silent: bool,
    /// The server can stream what a command prints.
    follows_output: bool,
    pages: mpsc::UnboundedSender<Page>,
    /// [`Cut::unpacked`], and how much of it was looked at.
    unpacked: (Arc<AtomicU64>, u64),
}

/// What a diff is against, and the lines it adds and removes.
type Preview = (Option<String>, u64, u64);

/// The folder whose changes are followed.
struct Checkout {
    /// None once the server has ended the stream.
    request: Option<RequestId>,
    cwd: String,
    /// Of the last status the diff was asked for.
    revision: String,
    /// What the files of the branch's diff add up to, once they are known.
    preview: Option<Preview>,
    status: Option<Changes>,
    /// The last status said that the folder is in no repository.
    no_repository: bool,
    /// What is known of it was said on a connection that is gone. It is shown until the next one
    /// says the same or something else: without it a diff would go and come again.
    of_before: bool,
}

impl Checkout {
    /// The status, with the lines of the diff where there is one.
    fn changes(&self) -> Option<Changes> {
        let mut changes = self.status.clone()?;
        changes.cwd.clone_from(&self.cwd);
        if let Some((base, insertions, deletions)) = &self.preview {
            changes.base.clone_from(base);
            changes.insertions = *insertions;
            changes.deletions = *deletions;
        }
        Some(changes)
    }
}

/// An answer to [`Action::LoadOlder`].
struct Page {
    thread: String,
    cursor: String,
    page: Result<HistoryPage, HttpError>,
}

/// A new id, as the web app makes them: `new_id("thread")`.
#[must_use]
pub fn new_id(kind: &str) -> String {
    commands::id(kind, random())
}

/// 128 random bits, for what nobody else may guess.
#[must_use]
pub fn random_word() -> String {
    random().iter().map(|byte| format!("{byte:02x}")).collect()
}

/// `crypto.randomUUID()`.
#[must_use]
pub fn random_uuid() -> String {
    let word = random_word();
    let (a, b, c, d) = (&word[..8], &word[8..12], &word[13..16], &word[17..20]);
    format!("{a}-{b}-4{c}-8{d}-{}", &word[20..])
}

fn random() -> [u8; 16] {
    let mut bytes = [0; 16];
    // Without randomness ids would repeat, and a repeated command is not done.
    #[expect(clippy::expect_used, reason = "no system this runs on is without it")]
    getrandom::fill(&mut bytes).expect("the system's random numbers");
    bytes
}

fn fraction() -> f64 {
    f64::from(random()[0]) / 255.0
}

impl Worker {
    async fn run(mut self) {
        self.show_kept_list().await;
        loop {
            let event = match self.attempt().await {
                Ok(event) => event,
                Err(Closed) => return,
            };
            let mut effect = step(&mut self.state, event, fraction());
            self.give_up_early();
            loop {
                let wait = match effect {
                    Some(Effect::Wait(delay)) => delay,
                    _ => Duration::ZERO,
                };
                self.publish_connection(wait);
                let event = match effect {
                    Some(Effect::Connect) => break,
                    Some(Effect::Wait(delay)) => self.pause(Some(Instant::now() + delay)).await,
                    None => self.pause(None).await,
                };
                match event {
                    Ok(event) => effect = step(&mut self.state, event, fraction()),
                    Err(Closed) => return,
                }
            }
        }
    }

    /// Until the time has come or the user asks. Other actions are kept or refused.
    async fn pause(&mut self, until: Option<Instant>) -> Result<connection::Event, Closed> {
        loop {
            if self.wakes.slept() {
                return Ok(connection::Event::RetryNow);
            }
            let deadline = self.commands.iter().map(|command| command.deadline).min();
            let settling = self.settling();
            let look = Instant::now() + LOOK_EVERY;
            tokio::select! {
                action = self.inbox.recv() => match action.ok_or(Closed)? {
                    Action::RetryNow => {
                        self.hears_press();
                        return Ok(connection::Event::RetryNow);
                    }
                    Action::Reach => if !self.waits_for_a_press() {
                        return Ok(connection::Event::RetryNow);
                    },
                    Action::Ways(ways) => if self.change_ways(ways) {
                        return Ok(connection::Event::RetryNow);
                    },
                    Action::AllowUnencrypted(yes) => if self.allow_unencrypted(yes) {
                        return Ok(connection::Event::RetryNow);
                    },
                    Action::UseFound { origin, yes } => if self.use_found(&origin, yes) {
                        return Ok(connection::Event::RetryNow);
                    },
                    Action::Hidden(hidden) => self.ways.hide(hidden),
                    Action::Wake(wake) => {
                        if self.wakes.take(wake).is_some() {
                            return Ok(connection::Event::RetryNow);
                        }
                    }
                    Action::Close => {
                        self.give_up();
                        return Err(Closed);
                    }
                    Action::Keep(done) => self.keep_now(done),
                    Action::NewOrder(order) => if self.put_in_order(order) {
                        return Ok(connection::Event::RetryNow);
                    },
                    Action::PairDirectly(origin) => self.pair_directly(&origin),
                    Action::Unpair(origin) => if self.unpair(&origin) {
                        return Ok(connection::Event::RetryNow);
                    },
                    Action::Open(thread) => {
                        self.open(thread);
                        self.show_kept_threads().await;
                    }
                    Action::OnScreen(threads) => {
                        self.watch(threads);
                        self.show_kept_threads().await;
                    }
                    Action::Folders(folders) => self.folders = folders,
                    Action::Ahead(threads) => {
                        self.load_ahead(threads);
                        self.show_kept_threads().await;
                    }
                    Action::Send { thread, message } => {
                        self.not_sent(thread, message, NOT_CONNECTED, false);
                    }
                    Action::Branches { .. } => {}
                    Action::Stop { .. }
                    | Action::Queued { .. }
                    | Action::Switch { .. }
                    | Action::Run(_)
                    | Action::LoadOlder
                    | Action::LoadOlderOf(_) => {
                        self.fail("Not connected.");
                    }
                    Action::CloseRun => self.drop_run(),
                    Action::HoldFamily {
                        thread,
                        list,
                        answer,
                    } => self.hold_family(&thread, list, &answer),
                    Action::Call { number, .. } => self.call_offline(number),
                    Action::Access { number, ask } => self.access(number, ask),
                    Action::Connect { number, ask } => self.connect_link(number, ask),
                    Action::Fetch {
                        number,
                        source,
                        decode,
                    } => self.get(number, source, decode),
                    Action::PlayOn { address, open } => self.relay.play(&address, open),
                    Action::Save {
                        number,
                        folder,
                        name,
                        bytes,
                        over,
                    } => self.save(number, folder, name, bytes, over),
                    Action::SnapShot {
                        number,
                        desktop,
                        ask,
                        captured_at,
                    } => self.snap_shot(number, desktop, ask, captured_at),
                    Action::Upload {
                        number,
                        path,
                        mime,
                        bytes,
                    } => self.put(number, path, mime, bytes),
                    Action::Voice(ask) => self.voice(ask),
                    Action::ReadAloud(ask) => self.read_aloud(ask),
                    Action::Follow { number, follow } => self.follow_later(number, follow),
                    Action::Unfollow { number } => {
                        self.unfollow(number);
                    }
                    Action::Details { item, open } => self.want(None, item, open),
                    Action::DetailsOf { thread, item, open } => self.want(Some(&thread), item, open),
                    action @ (Action::Watch { .. }
                    | Action::Tell { .. }
                    | Action::Unwatch { .. }
                    | Action::Screen { .. }
                    | Action::Forward { .. }
                    | Action::Door { .. }
                    | Action::Host { .. }
                    | Action::DeviceHub { .. }
                    | Action::BrowserFile { .. }) => self.watching(action),
                    action @ (Action::Decide { .. }
                    | Action::Answer { .. }
                    | Action::Dismiss { .. }) => self.refuse(action),
                },
                paired = direct::paired(&mut self.ways.pairing) => if self.take_paired(paired) {
                    return Ok(connection::Event::RetryNow);
                },
                (at, tended) = self.ways.learning.tended() => if self.take_tended(at, tended) {
                    return Ok(connection::Event::RetryNow);
                },
                () = at(until) => return Ok(connection::Event::Due),
                () = at(deadline) => self.expire(),
                () = at(settling) => self.publish_shell(),
                () = tokio::time::sleep_until(look) => if self.ways.has_tailscale_back() {
                    return Ok(connection::Event::RetryNow);
                },
            }
        }
    }

    /// Connects and stays until the socket ends; the event says why it did.
    async fn attempt(&mut self) -> Result<connection::Event, Closed> {
        let failed = |reason: Failure| connection::Event::Failed { reason, held: None };
        let refused = |reason: Failure, way_out| connection::Event::Refused { reason, way_out };
        let opened = self.dial();
        tokio::pin!(opened);
        let (mut woken, mut reach) = (false, false);
        let (opened, tried) = loop {
            // An attempt that ran into a sleep is likely stuck.
            if self.wakes.slept() {
                opened.set(self.dial());
            }
            let settling = self.settling();
            tokio::select! {
                opened = &mut opened => break opened,
                action = self.inbox.recv() => match action.ok_or(Closed)? {
                    action if self.early.is_some() && early::waits(&action) => self.keep_early(action),
                    Action::Open(thread) => {
                        self.open(thread);
                        self.show_kept_threads().await;
                    }
                    Action::OnScreen(threads) => {
                        self.watch(threads);
                        self.show_kept_threads().await;
                    }
                    Action::Folders(folders) => self.folders = folders,
                    Action::Ahead(threads) => {
                        self.load_ahead(threads);
                        self.show_kept_threads().await;
                    }
                    Action::Send { thread, message } => {
                        self.not_sent(thread, message, NOT_CONNECTED, false);
                    }
                    Action::Stop { .. }
                    | Action::Queued { .. }
                    | Action::Switch { .. }
                    | Action::Run(_) => self.fail("Not connected."),
                    Action::Branches { .. }
                    | Action::LoadOlder
                    | Action::LoadOlderOf(_) => {}
                    // The attempt may have begun before there was anything to reach.
                    Action::RetryNow => {
                        self.hears_press();
                        woken = true;
                    }
                    Action::Reach => reach = true,
                    Action::Ways(ways) => if self.change_ways(ways) {
                        opened.set(self.dial());
                    },
                    Action::AllowUnencrypted(yes) => if self.allow_unencrypted(yes) {
                        opened.set(self.dial());
                    },
                    Action::UseFound { origin, yes } => if self.use_found(&origin, yes) {
                        opened.set(self.dial());
                    },
                    Action::Hidden(hidden) => self.ways.hide(hidden),
                    Action::Wake(wake) => match self.wakes.take(wake) {
                        Some(Wake::Slept) => opened.set(self.dial()),
                        // A slow attempt is let finish; a failed one is soon tried again.
                        other => woken |= other.is_some(),
                    },
                    Action::Close => {
                        self.give_up();
                        return Err(Closed);
                    }
                    Action::Keep(done) => self.keep_now(done),
                    Action::NewOrder(order) => if self.put_in_order(order) {
                        opened.set(self.dial());
                    },
                    Action::PairDirectly(origin) => self.pair_directly(&origin),
                    Action::Unpair(origin) => if self.unpair(&origin) {
                        opened.set(self.dial());
                    },
                    Action::CloseRun => self.drop_run(),
                    Action::HoldFamily {
                        thread,
                        list,
                        answer,
                    } => self.hold_family(&thread, list, &answer),
                    Action::Call { number, .. } => self.call_offline(number),
                    Action::Access { number, ask } => self.access(number, ask),
                    Action::Connect { number, ask } => self.connect_link(number, ask),
                    Action::Fetch {
                        number,
                        source,
                        decode,
                    } => self.get(number, source, decode),
                    Action::PlayOn { address, open } => self.relay.play(&address, open),
                    Action::Save {
                        number,
                        folder,
                        name,
                        bytes,
                        over,
                    } => self.save(number, folder, name, bytes, over),
                    Action::SnapShot {
                        number,
                        desktop,
                        ask,
                        captured_at,
                    } => self.snap_shot(number, desktop, ask, captured_at),
                    Action::Upload {
                        number,
                        path,
                        mime,
                        bytes,
                    } => self.put(number, path, mime, bytes),
                    Action::Voice(ask) => self.voice(ask),
                    Action::ReadAloud(ask) => self.read_aloud(ask),
                    Action::Follow { number, follow } => self.follow_later(number, follow),
                    Action::Unfollow { number } => {
                        self.unfollow(number);
                    }
                    Action::Details { item, open } => self.want(None, item, open),
                    Action::DetailsOf { thread, item, open } => self.want(Some(&thread), item, open),
                    action @ (Action::Watch { .. }
                    | Action::Tell { .. }
                    | Action::Unwatch { .. }
                    | Action::Screen { .. }
                    | Action::Forward { .. }
                    | Action::Door { .. }
                    | Action::Host { .. }
                    | Action::DeviceHub { .. }
                    | Action::BrowserFile { .. }) => self.watching(action),
                    action @ (Action::Decide { .. }
                    | Action::Answer { .. }
                    | Action::Dismiss { .. }) => self.refuse(action),
                },
                paired = direct::paired(&mut self.ways.pairing) => if self.take_paired(paired) {
                    opened.set(self.dial());
                },
                (at, tended) = self.ways.learning.tended() => if self.take_tended(at, tended) {
                    opened.set(self.dial());
                },
                () = at(settling) => self.publish_shell(),
            }
        };
        if opened.is_err() {
            self.drop_hint();
            self.lose_not_taken(&tried);
        }
        // The Keychain may have refused in this attempt.
        woken |= reach && !self.waits_for_a_press();
        // Not twice in a row, or wakes would undo the longer waits.
        let hurry = woken && !self.hurried && matches!(opened, Err(Unopened::Failed(_)));
        self.hurried = hurry;
        if !matches!(opened, Err(Unopened::Unapproved(_))) {
            self.unapproved = 0;
        }
        let mut landed = match opened {
            Ok(landed) => landed,
            Err(Unopened::Failed(reason)) if hurry => {
                return Ok(connection::Event::FailedAfterWake { reason });
            }
            Err(Unopened::Failed(reason)) => return Ok(failed(reason)),
            Err(Unopened::SignIn(reason)) => return Ok(refused(reason, WayOut::Pair)),
            Err(Unopened::Blocked(reason, way_out)) => return Ok(refused(reason, way_out)),
            Err(Unopened::Unapproved(reason)) => {
                self.unapproved = self.unapproved.saturating_add(1);
                return Ok(connection::Event::Unapproved {
                    reason,
                    waits: self.unapproved,
                });
            }
            Err(Unopened::OtherServer) => {
                return Ok(refused(crate::keys::OTHER_SERVER.into(), WayOut::Pair));
            }
            Err(Unopened::OtherVersion(reason)) => return Ok(refused(reason, WayOut::None)),
            // Only a tunnel is told that; the client opens none.
            Err(error @ (Unopened::NothingThere | Unopened::OwnPort | Unopened::TunnelOff)) => {
                return Ok(failed(error.words().into()));
            }
        };
        let mut tried = Some(tried);
        loop {
            match self.stay(landed, tried.take()).await? {
                Stayed::Ended(event) => return Ok(event),
                Stayed::Switch(next, how) => {
                    landed = *next;
                    tried = how;
                    // Nothing failed: the waiting times begin anew.
                    self.state = State::START;
                }
            }
        }
    }

    /// Stays connected until the socket ends. `tried`: the attempt that opened it, none for one
    /// over a better way that takes the place of another.
    async fn stay(&mut self, landed: Landed, tried: Option<Tried>) -> Result<Stayed, Closed> {
        self.signs.add();
        let since = Instant::now();
        let failures = match &self.state {
            State::Connecting { failures } => *failures,
            _ => 0,
        };
        step(&mut self.state, connection::Event::Opened, 0.0);
        let Landed {
            route,
            socket,
            capabilities,
            release,
            cut,
        } = landed;
        if let Some(kept) = &mut self.kept {
            kept.reached(release.map(|release| format!("{release} {}", opened::subscription(""))));
        }
        let paired_anew = self.gate.open(route);
        self.ways.pairs = capabilities.pairs_directly();
        self.ways.learning.gives = capabilities.gives_over_ssh();
        self.ways.quick = false;
        self.went_over(tried.as_ref(), tried.is_none());
        if paired_anew {
            self.tell(Event::PairedAnew);
        }
        let fresh = self.gate.keep_fresh();
        self.publish_connection(Duration::ZERO);
        let (pages, mut incoming) = mpsc::unbounded_channel();
        let conversation = Conversation::new(capabilities.ws_ack_window);
        let mut link = Link::new(socket, conversation, pages);
        link.follows_output = capabilities.command_output_streaming == Some(true);
        link.unpacked.0 = Arc::clone(&cut.unpacked);
        self.installation = capabilities.server_installation;
        let ended = self.converse(&mut link, &mut incoming).await;
        // One that was closed was reached for that, and one that this app gave up may live.
        if !link.fell_silent {
            self.signs.add();
        }
        // Only an attempt that follows at once goes on with it.
        if !matches!(ended, Ended::Stale) {
            self.spares.give_up();
        }
        // What was pressed is told as lost, or asked once more on the next one. The system would
        // still send it, and a "Stop" that comes a minute late ends another turn.
        if !matches!(ended, Ended::Closed | Ended::Switch(_)) {
            cut.cut();
        }
        self.gate.close();
        drop(fresh);
        if let Some(kept) = &mut self.kept {
            kept.flush();
        }
        // Whatever was under way on this socket gets no answer any more.
        self.lose_calls();
        self.lose_threads();
        if let Some(run) = &mut self.run {
            run.request = None;
            // Its terminal was not opened, and is not asked for again.
            if !run.opened {
                run.failed("The connection broke before the server answered.");
                self.publish_run();
            }
        }
        match ended {
            Ended::Closed => {
                link.out.close().await;
                Err(Closed)
            }
            Ended::Lost(reason) => {
                self.way_broke(since.elapsed(), failures);
                let via = self.gate.active().via();
                Ok(Stayed::Ended(connection::Event::Failed {
                    // It was connected: what broke is not known, and the next attempt says it.
                    reason: Failure {
                        via,
                        // The server may have said it on the socket.
                        foreign: true,
                        ..reason.into()
                    },
                    held: Some(since.elapsed()),
                }))
            }
            Ended::Stale => Ok(Stayed::Ended(connection::Event::Stale)),
            Ended::Switch(next) => {
                // What was written last still leaves.
                tokio::spawn(link.out.close());
                Ok(Stayed::Switch(next, None))
            }
            // What may be asked twice is asked on the new one. The old one is thrown away with what
            // the system holds of it; what a program in between has (ssh, a tunnel) or the network
            // cannot be called back.
            Ended::Replaced(next, tried) => Ok(Stayed::Switch(next, Some(tried))),
        }
    }

    async fn converse(
        &mut self,
        link: &mut Link,
        pages: &mut mpsc::UnboundedReceiver<Page>,
    ) -> Ended {
        if let Err(ended) = self.begin(link).await {
            return ended;
        }
        loop {
            if self.wakes.slept() {
                self.look_anew();
                if let Err(ended) = self.probe(link, Wake::Slept).await {
                    return ended;
                }
            }
            // While a long message goes out, what was pressed since has not left yet.
            let deadline = self.commands.iter().map(|command| command.deadline).min();
            let deadline = deadline.filter(|_| !link.out.busy());
            let silence = self.silence(link);
            let write = self.kept.as_ref().and_then(Keeper::due);
            let settling = self.settling();
            // Streams that failed.
            let again = [self.threads_again_at(), self.follows_again_at()];
            let again = again.into_iter().flatten().min();
            let look_at = self.ways.when();
            let read_at = self.ways.read_when();
            let tend_at = self.ways.learning.when();
            let step = tokio::select! {
                frame = link.socket.next() => self.hear(link, frame).await,
                Some(wrote) = link.out.wrote.recv() => match wrote {
                    Wrote::Long => {
                        self.start_over();
                        Ok(())
                    }
                    Wrote::Broke(reason) => Err(self.broke(link, reason)),
                },
                action = self.inbox.recv() => match action {
                    Some(action) => self.act(link, action).await,
                    None => Err(Ended::Closed),
                },
                Some(page) = pages.recv() => {
                    self.turn_page(page);
                    Ok(())
                }
                () = tokio::time::sleep_until(silence) => self.mind_silence(link).await,
                dialed = self.spares.came() => {
                    self.take_spare(link, dialed);
                    Ok(())
                }
                // The next try says so.
                () = self.gate.over() => {
                    self.spares.give_up();
                    Err(Ended::Stale)
                }
                came = self.ways.came() => match came {
                    Came::Looked(looked, there) => {
                        self.looked(looked, there);
                        Ok(())
                    }
                    Came::Tried(saved, came) => {
                        self.account_tried(saved, *came);
                        Ok(())
                    }
                    Came::TryAgain => {
                        self.try_account_again();
                        Ok(())
                    }
                    Came::Paired(paired) => {
                        let changed = self.take_paired(paired);
                        self.go_by_new_ways(changed)
                    }
                    Came::Tended(at, tended) => {
                        self.take_tended(at, tended);
                        Ok(())
                    }
                },
                () = at(look_at) => self.switch_or_look(link),
                () = at(read_at) => {
                    self.mind_tailscale();
                    Ok(())
                }
                () = at(tend_at) => {
                    self.tend();
                    Ok(())
                }
                () = at(deadline) => {
                    self.expire();
                    Ok(())
                }
                () = at(again) => match self.ask_threads_again(link).await {
                    Ok(()) => self.ask_follows_again(link).await,
                    ended => ended,
                },
                () = at(write) => {
                    if let Some(kept) = &mut self.kept {
                        kept.write_due();
                    }
                    Ok(())
                }
                () = at(settling) => {
                    self.publish_shell();
                    Ok(())
                }
            };
            if let Err(ended) = step {
                return ended;
            }
        }
    }

    /// What came from the server.
    async fn hear(
        &mut self,
        link: &mut Link,
        frame: Option<Result<Frame, SocketError>>,
    ) -> Result<(), Ended> {
        match frame {
            Some(Ok(Frame::Text(text))) => {
                self.settle_doubt(link, None);
                let bytes = link.bytes_of(&text);
                let about = link.conversation.about(&text);
                self.count_ahead(about, bytes);
                let received = self.receive(link, &text).await;
                self.tell_brought(link.conversation.is_amid());
                received
            }
            Some(Ok(Frame::Close(_))) | None => {
                Err(self.broke(link, "The server closed the connection.".to_owned()))
            }
            Some(Ok(other)) => {
                let mark = match &other {
                    Frame::Pong(mark) => Some(&**mark),
                    _ => None,
                };
                self.settle_doubt(link, mark);
                Ok(())
            }
            Some(Err(error)) => Err(self.broke(link, error.to_string())),
        }
    }

    /// A long message has left: what waited behind it has its minute from now.
    fn start_over(&mut self) {
        let again = Instant::now() + COMMAND_TIMEOUT;
        for command in &mut self.commands {
            command.deadline = command.deadline.max(again);
        }
    }

    async fn begin(&mut self, link: &mut Link) -> Result<(), Ended> {
        self.subscribe_shell(link).await?;
        self.subscribe_threads(link).await?;
        self.subscribe_vcs(link).await?;
        self.ask_details(link).await?;
        if let Some(run) = &mut self.run {
            run.attach(link).await?;
        }
        // Not what has waited too long, say while the machine slept.
        self.expire();
        for command in &mut self.commands {
            if command.method == UPLOAD {
                command.deadline = Instant::now() + UPLOAD_TIMEOUT;
                command.until = None;
            }
            command.send(link).await?;
        }
        self.follow_again(link).await?;
        self.ask_early(link).await
    }

    async fn subscribe_shell(&mut self, link: &mut Link) -> Result<(), Ended> {
        let mut payload = list_subscription();
        let kept = self.kept.as_ref();
        self.shell
            .can_go_on(kept.is_some_and(|kept| kept.list_goes_on(wall())));
        if let Some(sequence) = self.shell.resume_after() {
            payload["afterSequence"] = sequence.into();
            if let Some(log) = self.shell.log() {
                payload["eventLogId"] = log.into();
            }
        }
        link.shell = link
            .request("orchestration.subscribeShell", &payload)
            .await?;
        Ok(())
    }

    fn tell(&self, event: Event) {
        // Nobody listens when the app is closing.
        let _ = self.events.send(event);
        (self.wake)();
    }

    /// Gets a file beside the socket, which it does not need.
    fn get(&self, number: u64, source: Source, decode: Decoder) {
        let keys = self.gate.keys();
        let relay = Arc::clone(&self.relay);
        let (events, wake) = (self.events.clone(), Arc::clone(&self.wake));
        tokio::spawn(async move {
            let file = fetch(&keys, &relay, source, decode).await;
            // Nobody listens when the app is closing.
            let _ = events.send(Event::Fetched { number, file });
            wake();
        });
    }

    /// Writes a downloaded file beside the socket: a disk can be slow.
    fn save(&self, number: u64, folder: PathBuf, name: String, bytes: Arc<[u8]>, over: bool) {
        let (events, wake) = (self.events.clone(), Arc::clone(&self.wake));
        tokio::task::spawn_blocking(move || {
            let written = if over {
                crate::browse::write_over(&folder.join(&name), &bytes)
            } else {
                crate::browse::write_new(&folder, &name, &bytes)
            };
            let answer = match written {
                Ok(path) => Ok(Value::String(path.display().to_string())),
                Err(error) => Err(Refusal {
                    tag: String::new(),
                    text: error.to_string(),
                }),
            };
            // Nobody listens when the app is closing.
            let _ = events.send(Event::Answered { number, answer });
            wake();
        });
    }

    /// Takes a picture beside the socket: the system can ask the person first.
    fn snap_shot(
        &self,
        number: u64,
        desktop: Arc<dyn snapshot::Desktop>,
        ask: snapshot::Ask,
        captured_at: String,
    ) {
        let (events, wake) = (self.events.clone(), Arc::clone(&self.wake));
        tokio::task::spawn_blocking(move || {
            let answer = snapshot::answer(desktop.as_ref(), &ask, &captured_at);
            // Nobody listens when the app is closing.
            let _ = events.send(Event::Answered { number, answer });
            wake();
        });
    }

    /// Dictation, beside the socket.
    fn voice(&mut self, ask: dictation::Ask) {
        let wires = dictation::Wires {
            keys: self.gate.keys(),
            events: self.events.clone(),
            wake: Arc::clone(&self.wake),
        };
        self.dictation.take(ask, wires);
    }

    /// Reading aloud, beside the socket.
    fn read_aloud(&mut self, ask: read_aloud::Ask) {
        let wires = dictation::Wires {
            keys: self.gate.keys(),
            events: self.events.clone(),
            wake: Arc::clone(&self.wake),
        };
        self.reading.take(ask, wires);
    }

    /// Sends a file beside the socket.
    fn put(&self, number: u64, path: String, mime: &'static str, bytes: Arc<[u8]>) {
        let keys = self.gate.keys();
        let (events, wake) = (self.events.clone(), Arc::clone(&self.wake));
        tokio::spawn(async move {
            // The path carries what allows the upload, and the bytes are the person's.
            let sent = http::send_file(&keys, &path, mime, &bytes).await;
            let answer = sent.map_err(|error| calls::not_reached(&error.to_string()));
            let answer = answer.map(|()| Value::Null);
            // Nobody listens when the app is closing.
            let _ = events.send(Event::Answered { number, answer });
            wake();
        });
    }

    /// A request about who has access, beside the socket. Without a connection it fails: what a
    /// person pressed is not done later.
    fn access(&self, number: u64, ask: access::Ask) {
        let keys = self.gate.keys();
        let (events, wake) = (self.events.clone(), Arc::clone(&self.wake));
        tokio::spawn(async move {
            let answer = access::ask(&keys, &ask).await;
            // Nobody listens when the app is closing.
            let _ = events.send(Event::Access { number, answer });
            wake();
        });
    }

    /// A request about the link with the account. It goes on when this client is gone.
    fn connect_link(&self, number: u64, ask: connect::Ask) {
        let (events, wake) = (self.events.clone(), Arc::clone(&self.wake));
        // Its steps belong together: no better way is gone over to between them.
        let held = matches!(ask, connect::Ask::Switch { .. }).then(|| Arc::clone(&self.posting));
        connect::begin(self.gate.keys(), ask, move |heard| {
            let _held = &held;
            // Nobody listens when the app is closing.
            let _ = events.send(Event::Connect { number, heard });
            wake();
        });
    }

    /// The sockets of the preview browser are beside this one, which they do not need.
    fn watching(&mut self, action: Action) {
        match action {
            Action::Watch { number, watch } => {
                let tell = self.seen(number);
                (self.watches).start(number, self.gate.keys(), watch, tell);
            }
            Action::Screen { number, screen } => {
                let tell = Arc::new(self.seen(number));
                let (outbox, inbox) = tokio::sync::mpsc::unbounded_channel();
                self.watches.add(number, outbox);
                tokio::spawn(screen::run(self.gate.keys(), screen, inbox, tell));
            }
            Action::Forward { number, forward } => {
                let tell = Arc::new(self.seen(number));
                let (outbox, inbox) = tokio::sync::mpsc::unbounded_channel();
                self.watches.add(number, outbox);
                tokio::spawn(forward::run(self.gate.keys(), forward, inbox, tell));
            }
            Action::Door { number, door } => {
                let tell = Arc::new(self.seen(number));
                let (outbox, inbox) = tokio::sync::mpsc::unbounded_channel();
                self.watches.add(number, outbox);
                tokio::spawn(door.run(self.gate.keys(), inbox, tell));
            }
            Action::Host { number, host } => {
                let tell = Arc::new(self.seen(number));
                let (outbox, inbox) = tokio::sync::mpsc::unbounded_channel();
                self.watches.add(number, outbox);
                tokio::spawn(host.run(self.gate.keys(), inbox, tell));
            }
            Action::DeviceHub { number, follow } => {
                let tell = Arc::new(self.seen(number));
                let (outbox, inbox) = tokio::sync::mpsc::unbounded_channel();
                self.watches.add(number, outbox);
                tokio::spawn(crate::devices::hub::run(
                    self.gate.keys(),
                    follow,
                    inbox,
                    tell,
                ));
            }
            Action::Tell { number, message } => self.watches.send(number, message.0),
            Action::Unwatch { number } => self.watches.stop(number),
            Action::BrowserFile { number, job } => {
                let (events, wake) = (self.events.clone(), Arc::clone(&self.wake));
                let keys = self.gate.keys();
                tokio::spawn(async move {
                    let answer = crate::browser_files::run(keys, job).await;
                    // Nobody listens when the app is closing.
                    let _ = events.send(Event::Answered { number, answer });
                    wake();
                });
            }
            _ => {}
        }
    }

    fn seen(&self, number: u64) -> impl Fn(Seen) + Send + Sync + 'static {
        let (events, wake) = (self.events.clone(), Arc::clone(&self.wake));
        move |seen| {
            // Nobody listens when the app is closing.
            let _ = events.send(Event::Seen { number, seen });
            wake();
        }
    }

    fn publish(&self, change: impl FnOnce(&mut View)) {
        self.publisher.send_modify(change);
        (self.wake)();
    }

    fn publish_connection(&self, retry_in: Duration) {
        if self.publisher.borrow().connection != self.state {
            let state = self.state.clone();
            self.publish(|view| {
                view.connection = state;
                view.retry_in = retry_in;
            });
        }
    }

    fn publish_run(&self) {
        let run = self.run.as_ref().map(|run| Arc::new(run.view.clone()));
        if self.publisher.borrow().run != run {
            self.publish(|view| view.run = run);
        }
    }

    /// The terminal stays on the server: it cannot be told while offline.
    fn drop_run(&mut self) {
        self.run = None;
        self.publish_run();
    }

    fn hold_family(&mut self, thread: &str, list: u64, answer: &Value) {
        if self.shell.hold_family(thread, list, answer) {
            self.publish_shell();
        }
    }

    /// The list as it is now, with what is seen of it now ([`ShellFold::observe`]).
    fn publish_shell(&mut self) {
        self.shell.observe(wall());
        let shell = Arc::new(self.shell.view());
        self.publish(|view| view.shell = shell);
    }

    /// When a thread that stopped working has been waited for long enough.
    fn settling(&self) -> Option<Instant> {
        let left = self.shell.due()? - wall();
        Some(Instant::now() + Duration::from_millis(u64::try_from(left).unwrap_or_default()))
    }
}

/// How the list is asked for.
pub(crate) fn list_subscription() -> Value {
    json!({"requestCompletionMarker": true, "omitIdleSubagents": true})
}

enum Ended {
    Closed,
    Lost(String),
    /// A wake found the socket dead: another one is opened at once.
    Stale,
    /// Another one is open over a better way.
    Switch(Box<Landed>),
    /// This one is silent, and another one is open.
    Replaced(Box<Landed>, Tried),
}

/// What comes after a connection.
enum Stayed {
    Ended(connection::Event),
    /// The next one, which is open. With the attempt that opened it, where the one before was dead.
    Switch(Box<Landed>, Option<Tried>),
}

impl Link {
    fn new(socket: Socket, conversation: Conversation, pages: mpsc::UnboundedSender<Page>) -> Self {
        let (sink, socket) = socket.split();
        Self {
            socket,
            out: Outbox::new(sink),
            conversation,
            shell: 0,
            heard: Instant::now(),
            proven: false,
            asked: None,
            doubt: None,
            wakes: 0,
            fell_silent: false,
            follows_output: false,
            pages,
            unpacked: (Arc::default(), 0),
        }
    }

    /// How long the message was on the line that came just now.
    fn bytes_of(&mut self, text: &str) -> u64 {
        let (count, seen) = &mut self.unpacked;
        let now = count.load(Ordering::Relaxed);
        match now - std::mem::replace(seen, now) {
            // It came as it is.
            0 => text.len() as u64,
            packed => packed,
        }
    }

    async fn send(&mut self, text: String) -> Result<(), Ended> {
        if self.out.send(text) {
            return Ok(());
        }
        let why = match self.out.wrote.try_recv() {
            Ok(Wrote::Broke(reason)) => reason,
            _ => "The server closed the connection.".to_owned(),
        };
        Err(Ended::Lost(why))
    }

    async fn request(&mut self, method: &str, payload: &Value) -> Result<RequestId, Ended> {
        let (id, text) = self.conversation.request(method, payload);
        self.send(text).await?;
        self.asked.get_or_insert_with(Instant::now);
        Ok(id)
    }

    async fn interrupt(&mut self, request: RequestId) -> Result<(), Ended> {
        match self.conversation.interrupt(request) {
            Some(interrupt) => self.send(interrupt).await,
            None => Ok(()),
        }
    }
}

impl Command {
    /// It changes nothing, and is asked again on the next connection.
    fn is_read(&self) -> bool {
        self.again && self.until.is_none()
    }

    async fn send(&mut self, link: &mut Link) -> Result<(), Ended> {
        self.sent = Instant::now();
        self.request = Some(link.request(self.method, &self.payload).await?);
        Ok(())
    }
}

/// The time of day, as the server's dates count it.
fn wall() -> Millis {
    let since = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    since.map_or(0, |since| {
        Millis::try_from(since.as_millis()).unwrap_or(Millis::MAX)
    })
}

/// Never, without a time.
async fn at(time: Option<Instant>) {
    match time {
        Some(time) => tokio::time::sleep_until(time).await,
        None => std::future::pending().await,
    }
}

/// The first request of an answer to an approval or a question.
fn answer_call(action: Action, id: &str) -> Option<(Call, Origin)> {
    let origin = |thread: String, request: String, feedback: Option<String>| Origin::Request {
        thread,
        request,
        feedback,
    };
    let (payload, origin) = match action {
        Action::Decide {
            thread,
            request,
            decision,
            feedback,
        } => {
            let payload = commands::decide(id, &thread, &request, decision, feedback.as_deref());
            (payload, origin(thread, request, feedback))
        }
        Action::Answer {
            thread,
            request,
            answers,
            attached,
        } => {
            let answering = Answering {
                thread,
                request,
                answers,
                attached,
                id: id.to_owned(),
            };
            if let Some(upload) = answering.upload() {
                // Sent once, as the answer is: the question may be another one after a break.
                let upload = upload.within(UPLOAD_TIMEOUT);
                return Some((upload, Origin::Answer(Box::new(answering))));
            }
            let payload = answering.command(None)?;
            (payload, origin(answering.thread, answering.request, None))
        }
        Action::Dismiss { thread, request } => {
            let payload = commands::dismiss(id, &thread, &request);
            (payload, origin(thread, request, None))
        }
        _ => return None,
    };
    Some((
        Call::change("orchestration.dispatchCommand", payload),
        origin,
    ))
}

/// What the web gave, or the refusal that stands for all that can go wrong there.
fn taken(got: Result<Vec<u8>, HttpError>) -> Result<Arc<[u8]>, Refusal> {
    got.map(Arc::from).map_err(|error| Refusal {
        tag: unloaded::tag_of(&error).to_owned(),
        text: error.to_string(),
    })
}

/// Where the system's player or web engine gets a file.
fn told_place(place: Result<crate::media_relay::Played, HttpError>) -> Result<Arc<[u8]>, Refusal> {
    match place {
        Ok(played) => Ok(serde_json::to_vec(&played).unwrap_or_default().into()),
        Err(HttpError::Status(status)) if status.is_client_error() => Err(Refusal {
            tag: String::new(),
            text: status.to_string(),
        }),
        Err(error) => Err(calls::not_reached(&error.to_string())),
    }
}

/// A file by a path that was signed for this session.
fn signed(got: Result<Vec<u8>, HttpError>) -> Result<Arc<[u8]>, Refusal> {
    got.map(Arc::from).map_err(|error| match error {
        // Only the server's "no" is one; everything else can be tried again.
        HttpError::SignInRefused | HttpError::Forbidden => Refusal {
            tag: unloaded::tag_of(&error).to_owned(),
            text: error.to_string(),
        },
        HttpError::Status(status) if status.is_client_error() => Refusal {
            tag: unloaded::tag_of(&error).to_owned(),
            text: status.to_string(),
        },
        error => calls::not_reached(&error.to_string()),
    })
}

async fn fetch(
    keys: &Keys,
    relay: &crate::media_relay::Relay,
    source: Source,
    decode: Decoder,
) -> Result<File, Refusal> {
    let bytes: Arc<[u8]> = match source {
        Source::File(bytes) => bytes,
        Source::Reach => {
            if !keys.reachable().await {
                return Err(calls::not_reached("The server cannot be reached now."));
            }
            Arc::default()
        }
        // As a browser's broken picture, whatever went wrong: it is not asked again by itself.
        Source::Web(address) => taken(http::foreign(&address, keys.trust()).await)?,
        Source::AgentIcon(address) => taken(http::agent_icon(&address, keys.trust()).await)?,
        Source::Media {
            address,
            served,
            kind,
        } => {
            let got = if served {
                http::served_media(keys, &address, kind).await
            } else {
                http::foreign_media(&address, keys.trust(), kind).await
            };
            match got {
                // The server has no login for that host: whoever asks gets it there.
                Err(error) if http::moved(served, &error) => {
                    return Err(Refusal {
                        tag: crate::attached::MOVED.to_owned(),
                        text: error.to_string(),
                    });
                }
                got if served => signed(got)?,
                got => taken(got)?,
            }
        }
        Source::Own(path) => match http::own_file(keys, &path).await {
            Ok(bytes) => bytes.into(),
            Err(error) => return Err(calls::not_reached(&error.to_string())),
        },
        Source::Played { path, of } => told_place(relay.open(keys, &path, &of).await)?,
        Source::Shown { path, at } => told_place(relay.page(keys, &path, at.as_deref()).await)?,
        Source::App(path) => told_place(relay.app(keys, &path).await)?,
        Source::Path(path) => signed(http::file(keys, &path).await)?,
        Source::Sized { path, largest } => signed(http::file_up_to(keys, &path, largest).await)?,
    };
    let given = Arc::clone(&bytes);
    // Takes a while for a large photo.
    let decoded = tokio::task::spawn_blocking(move || decode(&given)).await;
    Ok(File {
        bytes,
        decoded: decoded.ok().flatten(),
    })
}

#[cfg(test)]
mod told_tests {
    use super::*;

    #[test]
    fn a_password_is_not_printed() {
        let message = crate::browser_extras::answer_sign_in("who", Some(("ann", "tide")));
        let action = Action::Tell {
            number: 1,
            message: message.into(),
        };
        let printed = format!("{action:?}");
        assert!(
            printed.contains("ann") && !printed.contains("tide"),
            "{printed}"
        );
    }
}

//! The terminals of a server (`TerminalManager` in upstream's `Manager.ts`).
//!
//! One lock holds all state and every event is made and handed out under it,
//! so a subscriber that takes a snapshot and subscribes in one hold misses
//! nothing and gets nothing twice. Opening, resizing and closing a thread's
//! terminals also wait for each other, on a lock per thread.

mod attach;
mod lifecycle;
mod metadata;
mod poll;
mod session;
mod settle;
mod store;
mod watch;
mod write;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use talia_agent_scope::AgentScopes;
use talia_contracts_rpc::{TerminalAttachStreamEvent, TerminalSessionStatus};
use talia_kernel::{Env, FolderLeases, KeyedLocks, ScriptShell, WorktreeRestore};
use talia_prims::DateTimeUtc;
use tokio::runtime::Handle;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use crate::output::OutputQueue;
use crate::shell::Environment;

pub use attach::{AttachRequest, ObserveRequest, OutputStream};
pub use lifecycle::{CloseRequest, OpenRequest};
pub use metadata::MetadataStream;
pub use session::{Cursor, Key};
pub use write::{Authorize, SplitWrite, WritePhase, WriteRequest};

use session::Session;

pub(crate) const DEFAULT_COLS: u16 = 120;
pub(crate) const DEFAULT_ROWS: u16 = 30;

/// Says where no shell may start ([`WorktreeRestore::unfinished`]). Without it
/// one starts in every folder.
#[derive(Clone, Default)]
pub struct Worktrees(pub Option<Arc<dyn WorktreeRestore>>);

impl std::fmt::Debug for Worktrees {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Worktrees").field(&self.0.is_some()).finish()
    }
}

/// What a server's terminals are made with.
#[derive(Clone, Debug)]
pub struct Config {
    /// Where no shell may start.
    pub worktrees: Worktrees,
    /// Where histories are kept, `<state>/logs/terminals`.
    pub logs_dir: PathBuf,
    /// The server's environment.
    pub base_env: Environment,
    pub home: PathBuf,
    /// The server's data directory, for the programs it installed for agents.
    pub data_dir: Option<PathBuf>,
    pub server_version: String,
    /// The program terminals get as `BROWSER` unless they have one.
    pub browser: Option<PathBuf>,
    pub history_line_limit: usize,
    pub history_byte_limit: usize,
    /// How long a process has after a polite signal.
    pub kill_grace: Duration,
    /// How often the shells are looked at for running commands.
    pub subprocess_poll: Duration,
    /// Where shells run with a limit on their memory, if that is turned on.
    pub scopes: AgentScopes,
}

impl Config {
    /// Upstream's limits.
    #[must_use]
    pub fn new(logs_dir: PathBuf, base_env: Environment) -> Self {
        let home = base_env.get(std::ffi::OsStr::new("HOME"));
        Self {
            logs_dir,
            home: home.map(PathBuf::from).unwrap_or_default(),
            base_env,
            data_dir: None,
            server_version: "0.0.0".into(),
            browser: None,
            history_line_limit: 5000,
            history_byte_limit: 8 * 1024 * 1024,
            kill_grace: Duration::from_secs(1),
            subprocess_poll: Duration::from_secs(1),
            scopes: AgentScopes::default(),
            worktrees: Worktrees::default(),
        }
    }
}

/// What a subscriber did with an event.
pub(crate) enum Delivery {
    Keep,
    /// It could not take more and is no longer subscribed.
    Overflowed,
}

type Listen = Box<dyn FnMut(&TerminalAttachStreamEvent) -> Delivery + Send>;

struct Listener {
    key: Key,
    /// A viewer that is behind once this listener overflows.
    viewer: Option<(String, Arc<std::sync::atomic::AtomicBool>)>,
    listen: Listen,
    /// What waits for a client, and the longest history it takes.
    queue: Option<(Arc<OutputQueue>, Option<usize>)>,
}

#[derive(Debug, Default)]
struct Viewer {
    streams: usize,
    grid: Option<(u16, u16)>,
    /// Its replies to terminal queries are the ones written.
    answers_queries: bool,
    behind_streams: usize,
    /// How far its output got, for the queries it was sent.
    delivered: Option<attach::Delivered>,
}

#[derive(Default)]
struct State {
    sessions: BTreeMap<Key, Session>,
    /// Ids that were closed, so a resuming client does not open them anew.
    closed: HashSet<Key>,
    viewers: HashMap<Key, BTreeMap<String, Viewer>>,
    listeners: BTreeMap<u64, Listener>,
    /// Readers of the metadata feed.
    watchers: BTreeMap<u64, metadata::Watcher>,
    /// The tasks writing histories.
    writers: BTreeMap<Key, store::Writer>,
    /// A task is looking at what the shells run.
    polling: bool,
    /// Input held back or being written in parts, by session.
    inputs: HashMap<Key, write::Inputs>,
    /// The server is shutting down: nothing new runs.
    stopping: bool,
    ids: u64,
}

impl State {
    fn next_id(&mut self) -> u64 {
        self.ids += 1;
        self.ids
    }

    fn publish(&mut self, key: &Key, event: &TerminalAttachStreamEvent) {
        self.unsubscribe_behind(key, |listener| {
            matches!((listener.listen)(event), Delivery::Overflowed)
        });
    }

    /// Takes away the terminal's listeners that `lost` their queue, in the same
    /// hold of the state: nothing may reach them before they subscribe again.
    fn unsubscribe_behind(&mut self, key: &Key, mut lost: impl FnMut(&mut Listener) -> bool) {
        let mut behind = Vec::new();
        self.listeners.retain(|_, listener| {
            if listener.key != *key || !lost(listener) {
                return true;
            }
            behind.extend(listener.viewer.take());
            false
        });
        for (viewer, flag) in behind {
            if let Some(viewer) = self.viewers.get_mut(key).and_then(|v| v.get_mut(&viewer)) {
                viewer.behind_streams += 1;
                flag.store(true, std::sync::atomic::Ordering::SeqCst);
            }
        }
    }
}

struct Inner {
    env: Env,
    config: Config,
    /// Without it nobody else changes the folders of terminals.
    leases: Option<Arc<dyn FolderLeases>>,
    /// Names this server's run, so clients see that generations started over.
    id: String,
    state: Mutex<State>,
    locks: KeyedLocks<String>,
    /// Where background work runs; output arrives on threads of its own.
    runtime: Handle,
    /// Processes being ended and other work that must finish on shutdown.
    tasks: TaskTracker,
    /// Ends the waiting of tasks that would otherwise run on.
    stop: CancellationToken,
}

/// Every terminal of the server. Cheap to clone.
#[derive(Clone)]
pub struct Terminals(Arc<Inner>);

impl std::fmt::Debug for Terminals {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Terminals").finish_non_exhaustive()
    }
}

impl Inner {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn now(&self) -> String {
        DateTimeUtc::now(&*self.env.clock).format_iso()
    }

    fn generation(&self, state: &mut State) -> String {
        format!("{}:{}", self.id, state.next_id())
    }
}

/// Runs to its end even if the caller is dropped: a terminal half started
/// would stay that way.
async fn detached<T: Send + 'static>(
    tasks: &TaskTracker,
    work: impl Future<Output = T> + Send + 'static,
) -> T {
    match tasks.spawn(work).await {
        Ok(done) => done,
        // Nothing cancels the task, so this is its panic.
        Err(error) => std::panic::resume_unwind(error.into_panic()),
    }
}

fn is_running(session: &Session) -> bool {
    session.status == TerminalSessionStatus::Running && session.process.is_some()
}

impl Terminals {
    /// The process and program of a terminal's running shell.
    #[must_use]
    pub(crate) fn shell(&self, thread_id: &str, terminal_id: &str) -> Option<ScriptShell> {
        let state = self.0.state();
        let key = (thread_id.to_owned(), terminal_id.to_owned());
        let session = state.sessions.get(&key).filter(|s| is_running(s))?;
        Some(ScriptShell {
            pid: session.pid()?,
            shell: session.shell.clone()?,
        })
    }

    /// # Panics
    ///
    /// Outside a tokio runtime.
    #[must_use]
    pub fn new(env: Env, config: Config, leases: Option<Arc<dyn FolderLeases>>) -> Self {
        let id = env.uuids.v4().to_string();
        if let Err(error) = std::fs::create_dir_all(&config.logs_dir) {
            tracing::warn!(%error, "could not create the folder of terminal histories");
        }
        Self(Arc::new(Inner {
            env,
            config,
            leases,
            id,
            state: Mutex::default(),
            locks: KeyedLocks::default(),
            runtime: Handle::current(),
            tasks: TaskTracker::new(),
            stop: CancellationToken::new(),
        }))
    }
}

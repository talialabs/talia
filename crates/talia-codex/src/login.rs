//! `codex login` and `codex logout` in a terminal rewrite `auth.json` behind
//! this server's back. The home is watched for it (`CodexDriver.ts:480-560`,
//! `watchDirectoryReplacements.ts`), and each rewrite starts a new [`Login`]:
//! what a check or a session learned about the one before is no longer told.
//! Where no watcher can be made, or it no longer answers, `auth.json` is looked
//! at at intervals.

use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use notify::{Config, Event, EventKindMask, RecommendedWatcher, RecursiveMode, Watcher as _};
use serde_json::Value;
use talia_prims::clock::{Clock, Sleep};
use talia_watch::WatchThread;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::helper::Helper;

/// A rewrite is often several events.
const DEBOUNCE: Duration = Duration::from_millis(250);
/// How often a home that is not there is looked for.
const MISSING: Duration = Duration::from_secs(1);
/// How often `auth.json` is looked at when it cannot be watched.
const LOOK_AGAIN: Duration = Duration::from_secs(2);

/// What a watcher calls with each of its events.
type Received = Box<dyn FnMut(notify::Result<Event>) + Send>;
/// Makes a watcher of the system, which has only so many for all of a user's
/// programs. A test gives one that fails.
type NewWatcher = fn(Received, Config) -> notify::Result<RecommendedWatcher>;

fn system(received: Received, config: Config) -> notify::Result<RecommendedWatcher> {
    RecommendedWatcher::new(received, config)
}

/// One state of `auth.json`, from one rewrite to the next.
#[derive(Default)]
pub(crate) struct Login {
    /// The file has been rewritten since.
    pub replaced: CancellationToken,
    /// Email and workspace, once a check of this state has found both.
    account: Mutex<Option<(String, String)>>,
}

impl Login {
    fn account(&self) -> Option<(String, String)> {
        let account = self.account.lock();
        account.unwrap_or_else(PoisonError::into_inner).clone()
    }
}

/// The login of an instance, as its checks and its sessions see it.
#[derive(Clone, Default)]
pub(crate) struct Logins(Arc<Mutex<Arc<Login>>>);

impl Logins {
    pub fn current(&self) -> Arc<Login> {
        let current = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(&current)
    }

    fn renew(&self) {
        let mut current = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let before = std::mem::take(&mut *current);
        drop(current);
        before.replaced.cancel();
    }

    /// Keeps what a check that began with `checked` found about the account.
    /// A rewrite can renew the same login, so only a check of this state says
    /// whose it is.
    pub fn confirm(&self, checked: &Arc<Login>, auth: &Value) {
        let (Some(email), Some(workspace)) = (auth["email"].as_str(), auth["workspaceId"].as_str())
        else {
            return;
        };
        if Arc::ptr_eq(checked, &self.current()) {
            let account = checked.account.lock();
            let mut account = account.unwrap_or_else(PoisonError::into_inner);
            *account = Some((email.to_owned(), workspace.to_owned()));
        }
    }

    /// `isUsageLoginCurrent` of a session that was opened with `opened`.
    /// `retry` is what another instance of the same home has confirmed.
    pub fn is_current(&self, opened: &Arc<Login>, retry: Option<(&str, &str)>) -> bool {
        let current = self.current();
        let account = opened.account();
        let same = |(email, workspace): (&str, &str)| {
            account
                .as_ref()
                .is_some_and(|(at, within)| at == email && within == workspace)
        };
        if account.is_some() && retry.is_some_and(|retry| !same(retry)) {
            return false;
        }
        if Arc::ptr_eq(opened, &current) {
            return true;
        }
        if account.is_none() {
            return false;
        }
        match current.account() {
            Some(current) => account == Some(current),
            // The login is being renewed: a retry still belongs to the last
            // one confirmed.
            None => retry.is_some_and(same),
        }
    }
}

/// Which folder is at a path: another one after the home was replaced.
type Identity = Option<(u64, u64, Option<SystemTime>)>;

fn identity(path: &Path) -> Identity {
    let found = std::fs::metadata(path).ok()?;
    Some((found.dev(), found.ino(), found.created().ok()))
}

/// What an event of the watcher can mean.
struct Seen {
    /// The home itself may be another folder, or gone.
    home: bool,
    auth: bool,
}

/// Ends the watch when dropped.
pub(crate) struct Watch(JoinHandle<()>);

impl Drop for Watch {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Watches `auth.json` in `home`. Each rewrite starts a new login at once;
/// when they have settled, `helper` is stopped and the receiver is told.
/// `first` is waited for before the watch begins.
pub(crate) fn watch(
    home: PathBuf,
    first: impl Future<Output = ()> + Send + 'static,
    clock: Arc<dyn Clock>,
    logins: Logins,
    helper: Arc<Helper>,
) -> (Watch, mpsc::Receiver<()>) {
    watch_by(system, home, first, clock, logins, helper)
}

fn watch_by(
    new: NewWatcher,
    home: PathBuf,
    first: impl Future<Output = ()> + Send + 'static,
    clock: Arc<dyn Clock>,
    logins: Logins,
    helper: Arc<Helper>,
) -> (Watch, mpsc::Receiver<()>) {
    let (tell, told) = mpsc::channel(1);
    let task = tokio::spawn(async move {
        first.await;
        let home = std::path::absolute(&home).unwrap_or(home);
        let auth = home.join("auth.json");
        let mut folders = match Folders::new(home, new, clock.clone()).await {
            Ok(folders) => folders,
            Err(error) => {
                tracing::warn!(%error, "a Codex login is looked for at intervals, as it cannot be watched for");
                look(&auth, &*clock, &logins, &helper, &tell).await;
                return;
            }
        };
        let mut due: Option<Sleep> = None;
        loop {
            let watched = folders.watched;
            let rewritten = tokio::select! {
                seen = folders.events.recv() => match seen {
                    Some(seen) => folders.saw(&seen).await,
                    None => break,
                },
                // Made only when polled: the sleep is not started while the
                // home is watched.
                () = async { clock.sleep(MISSING).await }, if !watched => folders.arm().await,
                () = async { if let Some(due) = &mut due { due.await } }, if due.is_some() => {
                    due = None;
                    // A running app-server can keep the login it started with.
                    helper.invalidate().await;
                    // One that waits already is enough.
                    let _ = tell.try_send(());
                    Ok(false)
                }
            };
            let rewritten = match rewritten {
                Ok(rewritten) => rewritten,
                Err(error) => {
                    tracing::warn!(%error, "a Codex login is looked for at intervals from now on");
                    // What the watcher did not tell any more is not known.
                    logins.renew();
                    helper.invalidate().await;
                    let _ = tell.try_send(());
                    look(&auth, &*clock, &logins, &helper, &tell).await;
                    return;
                }
            };
            if rewritten {
                logins.renew();
                due = Some(clock.sleep(DEBOUNCE));
            }
        }
    });
    (Watch(task), told)
}

/// In place of the watch: tells of a rewrite of `auth` when it next looks.
/// Never returns.
async fn look(
    auth: &Path,
    clock: &dyn Clock,
    logins: &Logins,
    helper: &Helper,
    tell: &mpsc::Sender<()>,
) {
    let state = || async {
        let file = tokio::fs::metadata(auth).await.ok()?;
        let changed = (file.mtime(), file.mtime_nsec());
        Some((file.dev(), file.ino(), changed, file.len()))
    };
    let mut before = state().await;
    loop {
        clock.sleep(LOOK_AGAIN).await;
        let now = state().await;
        if now != before {
            before = now;
            logins.renew();
            helper.invalidate().await;
            let _ = tell.try_send(());
        }
    }
}

/// The watches on a home and on the folder it is in. An error of theirs says
/// that the watcher no longer answers.
struct Folders {
    thread: WatchThread<Option<Armed>>,
    events: mpsc::UnboundedReceiver<Seen>,
    /// Whether the home is watched.
    watched: bool,
}

/// What of it is on the watcher's own thread.
struct Armed {
    home: PathBuf,
    watcher: RecommendedWatcher,
    /// The folder that was last seen at the home's path.
    identity: Identity,
    /// Whether the folder the home is in is watched.
    parent: bool,
}

impl Folders {
    async fn new(home: PathBuf, new: NewWatcher, clock: Arc<dyn Clock>) -> notify::Result<Self> {
        let (sender, events) = mpsc::unbounded_channel();
        let (own, auth) = (home.clone(), home.join("auth.json"));
        // Reading a file must not count: every check reads `auth.json`.
        let config = Config::default().with_event_kinds(EventKindMask::CORE);
        let received = move |event: notify::Result<Event>| {
            let seen = match &event {
                Ok(event) if !event.need_rescan() => Seen {
                    home: event.paths.contains(&own),
                    auth: event.paths.contains(&auth),
                },
                // Events were lost, so anything may have changed.
                _ => Seen {
                    home: true,
                    auth: true,
                },
            };
            if seen.home || seen.auth {
                let _ = sender.send(seen);
            }
        };
        let thread = WatchThread::new(clock);
        let made = thread.ask(move |armed: &mut Option<Armed>| {
            let mut first = Armed {
                home,
                watcher: new(Box::new(received), config)?,
                identity: None,
                parent: false,
            };
            // What is there now is checked anyway, so this first one tells nothing.
            let watched = first.arm();
            *armed = Some(first);
            Ok(watched)
        });
        let watched = made.await?;
        Ok(Self {
            thread,
            events,
            watched,
        })
    }

    /// Watches the home if it is there. True when it is watched from now on: a
    /// login written before has no event, so it counts as rewritten.
    async fn arm(&mut self) -> notify::Result<bool> {
        let arm = |armed: &mut Option<Armed>| Ok(armed.as_mut().is_some_and(Armed::arm));
        self.watched = self.thread.ask(arm).await?;
        Ok(self.watched)
    }

    /// Whether the login may have been rewritten.
    async fn saw(&mut self, seen: &Seen) -> notify::Result<bool> {
        if seen.home {
            let again = |armed: &mut Option<Armed>| Ok(armed.as_mut().and_then(Armed::follow));
            if let Some(watched) = self.thread.ask(again).await? {
                self.watched = watched;
                return Ok(watched);
            }
        }
        Ok(seen.auth && self.watched)
    }
}

impl Armed {
    /// Whether the home is watched now.
    fn arm(&mut self) -> bool {
        if !self.parent
            && let Some(parent) = self.home.parent()
        {
            let watched = self.watcher.watch(parent, RecursiveMode::NonRecursive);
            self.parent = watched.is_ok();
        }
        self.identity = identity(&self.home);
        self.identity.is_some()
            && self
                .watcher
                .watch(&self.home, RecursiveMode::NonRecursive)
                .is_ok()
    }

    /// Watches the home anew if it is another folder than before: a watch
    /// follows the folder it opened. Whether it is watched then.
    fn follow(&mut self) -> Option<bool> {
        if identity(&self.home) == self.identity {
            return None;
        }
        let _ = self.watcher.unwatch(&self.home);
        Some(self.arm())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use talia_prims::ManualClock;

    use super::*;

    fn auth(email: &str) -> Value {
        json!({ "email": email, "workspaceId": "team" })
    }

    /// `isUsageLoginCurrent`
    #[test]
    fn what_a_session_learned_counts_for_its_own_login() {
        let logins = Logins::default();
        let opened = logins.current();
        // A sibling has already confirmed another account than none.
        assert!(logins.is_current(&opened, Some(("ann@example.com", "team"))));
        logins.confirm(&opened, &auth("ann@example.com"));
        assert!(logins.is_current(&opened, None));
        assert!(!logins.is_current(&opened, Some(("ben@example.com", "team"))));

        // Rewritten: until a check says whose it is, only a retry that knows
        // the account goes on.
        logins.renew();
        assert!(opened.replaced.is_cancelled());
        assert!(!logins.is_current(&opened, None));
        assert!(logins.is_current(&opened, Some(("ann@example.com", "team"))));

        // A check of the old state comes too late to name the new one.
        logins.confirm(&opened, &auth("ben@example.com"));
        assert!(!logins.is_current(&opened, None));
        logins.confirm(&logins.current(), &auth("ann@example.com"));
        assert!(logins.is_current(&opened, None));

        logins.renew();
        logins.confirm(&logins.current(), &auth("ben@example.com"));
        assert!(!logins.is_current(&opened, None));

        // Nobody was known when it was opened.
        let unknown = logins.current();
        logins.renew();
        assert!(!logins.is_current(&unknown, None));
    }

    #[tokio::test]
    async fn a_login_is_noticed_without_a_watcher() {
        let temp = tempfile::tempdir().unwrap();
        let clock = Arc::new(ManualClock::at(0));
        let logins = Logins::default();
        let opened = logins.current();
        let helper = Arc::new(Helper::new(clock.clone()));
        let (_watch, mut told) = watch_by(
            |_, _| Err(notify::Error::io(std::io::Error::from_raw_os_error(24))),
            temp.path().to_owned(),
            std::future::ready(()),
            clock.clone(),
            logins,
            helper,
        );
        // Each time another one, as it is not known when the first look was.
        let mut login = String::new();
        while let Err(mpsc::error::TryRecvError::Empty) = told.try_recv() {
            login.push(' ');
            std::fs::write(temp.path().join("auth.json"), &login).unwrap();
            clock.advance(LOOK_AGAIN).await;
        }
        assert!(!told.is_closed());
        assert!(opened.replaced.is_cancelled());
    }

    #[tokio::test]
    async fn reading_the_file_is_not_a_rewrite() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("codex");
        std::fs::create_dir(&home).unwrap();
        std::fs::write(home.join("auth.json"), "{}").unwrap();
        let clock = Arc::new(ManualClock::at(0));
        let made = Folders::new(home.clone(), system, clock);
        let mut folders = made.await.unwrap();
        assert!(folders.watched);
        std::fs::read(home.join("auth.json")).unwrap();
        std::fs::write(home.join("history.jsonl"), "").unwrap();
        // The first event is of what comes after both.
        std::fs::rename(&home, temp.path().join("old")).unwrap();
        let seen = folders.events.recv().await.unwrap();
        assert!(seen.home && !seen.auth);
    }
}

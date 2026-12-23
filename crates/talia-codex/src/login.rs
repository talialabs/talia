//! `codex login` and `codex logout` in a terminal rewrite `auth.json` behind
//! this server's back. The home is watched for it (`CodexDriver.ts:480-560`,
//! `watchDirectoryReplacements.ts`), and each rewrite starts a new [`Login`]:
//! what a check or a session learned about the one before is no longer told.

use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use notify::{Config, Event, EventKindMask, RecommendedWatcher, RecursiveMode, Watcher as _};
use serde_json::Value;
use talia_prims::clock::{Clock, Sleep};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::helper::Helper;

/// A rewrite is often several events.
const DEBOUNCE: Duration = Duration::from_millis(250);
/// How often a home that is not there is looked for.
const MISSING: Duration = Duration::from_secs(1);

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
    let (tell, told) = mpsc::channel(1);
    let task = tokio::spawn(async move {
        first.await;
        let home = std::path::absolute(&home).unwrap_or(home);
        let Some(mut folders) = Folders::new(home) else {
            return;
        };
        let mut due: Option<Sleep> = None;
        loop {
            let watched = folders.watched;
            let rewritten = tokio::select! {
                seen = folders.events.recv() => match seen {
                    Some(seen) => folders.saw(&seen),
                    None => break,
                },
                // Made only when polled: the sleep is not started while the
                // home is watched.
                () = async { clock.sleep(MISSING).await }, if !watched => folders.arm(),
                () = async { if let Some(due) = &mut due { due.await } }, if due.is_some() => {
                    due = None;
                    // A running app-server can keep the login it started with.
                    helper.invalidate().await;
                    // One that waits already is enough.
                    let _ = tell.try_send(());
                    false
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

/// The watches on a home and on the folder it is in.
struct Folders {
    home: PathBuf,
    watcher: RecommendedWatcher,
    events: mpsc::UnboundedReceiver<Seen>,
    /// The folder that was last seen at the home's path.
    identity: Identity,
    /// Whether that folder is watched.
    watched: bool,
    /// Whether the folder the home is in is watched.
    parent: bool,
}

impl Folders {
    fn new(home: PathBuf) -> Option<Self> {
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
        let watcher = RecommendedWatcher::new(received, config)
            .inspect_err(|error| tracing::warn!(%error, "a Codex login cannot be watched for"))
            .ok()?;
        let mut folders = Self {
            home,
            watcher,
            events,
            identity: None,
            watched: false,
            parent: false,
        };
        // What is there now is checked anyway, so this first one tells nothing.
        folders.arm();
        Some(folders)
    }

    /// Watches the home if it is there. True when it is watched from now on: a
    /// login written before has no event, so it counts as rewritten.
    fn arm(&mut self) -> bool {
        if !self.parent
            && let Some(parent) = self.home.parent()
        {
            let watched = self.watcher.watch(parent, RecursiveMode::NonRecursive);
            self.parent = watched.is_ok();
        }
        self.identity = identity(&self.home);
        self.watched = self.identity.is_some()
            && self
                .watcher
                .watch(&self.home, RecursiveMode::NonRecursive)
                .is_ok();
        self.watched
    }

    /// Whether the login may have been rewritten.
    fn saw(&mut self, seen: &Seen) -> bool {
        // A watch follows the folder it opened, so a new one gets its own.
        if seen.home && identity(&self.home) != self.identity {
            let _ = self.watcher.unwatch(&self.home);
            return self.arm();
        }
        seen.auth && self.watched
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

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
    async fn reading_the_file_is_not_a_rewrite() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("codex");
        std::fs::create_dir(&home).unwrap();
        std::fs::write(home.join("auth.json"), "{}").unwrap();
        let mut folders = Folders::new(home.clone()).unwrap();
        assert!(folders.watched);
        std::fs::read(home.join("auth.json")).unwrap();
        std::fs::write(home.join("history.jsonl"), "").unwrap();
        // The first event is of what comes after both.
        std::fs::rename(&home, temp.path().join("old")).unwrap();
        let seen = folders.events.recv().await.unwrap();
        assert!(seen.home && !seen.auth);
    }
}

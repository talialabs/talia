//! The repository identity of project folders, looked up in the background
//! and cached (`project/ProjectEnrichmentService.ts`): a read answers with
//! what is known and asks for the rest, and every lookup that ends is
//! published.

pub(crate) mod remote;
mod resolve;

use std::collections::{BTreeMap, HashMap};
use std::ffi::OsString;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

use talia_app::Want;
use talia_contracts::RepositoryIdentity;
use talia_kernel::ForgeLogins;
use tokio::sync::broadcast;

pub(crate) use resolve::Resolver;
use resolve::Unavailable;

/// How long a lookup counts as resolved.
const RESOLVED_MS: i64 = 60_000;
/// How long git's own answer is kept: an identity, and none.
const FOUND_MS: i64 = 15 * 60_000;
const MISSING_MS: i64 = 60_000;
/// How long a failed lookup is not tried again.
const FAILED_MS: i64 = 5_000;
const CAPACITY: usize = 512;

#[derive(Clone)]
struct Entry {
    identity: Option<RepositoryIdentity>,
    /// When git last answered; `None` after a lookup that failed.
    asked: Option<i64>,
    /// When the last lookup ended.
    ended: i64,
    /// The git config as it was before that lookup.
    config: Stamp,
}

/// When `.git/config` was written and how long it is; `None` without that file.
type Stamp = Option<(SystemTime, u64)>;

fn config_stamp(root: &str) -> Stamp {
    let data = std::fs::metadata(Path::new(root).join(".git").join("config")).ok()?;
    Some((data.modified().ok()?, data.len()))
}

impl Entry {
    /// "No repository", said by a config that has changed since: a remote may
    /// have been added. Upstream keeps such an answer for its minute, but its
    /// first lookup is slow enough to see a remote added right after the
    /// project was made; this one is not.
    fn outdated(&self, root: &str) -> bool {
        self.identity.is_none() && self.config.is_some() && self.config != config_stamp(root)
    }
}

#[derive(Default)]
struct State {
    entries: HashMap<String, Entry>,
    /// The lookups under way, each with its number.
    pending: HashMap<String, u64>,
    next: u64,
}

/// The time in epoch milliseconds.
type Now = Box<dyn Fn() -> i64 + Send + Sync>;

pub(crate) struct Identities {
    resolver: Resolver,
    /// Asked about hosts that no forge's name claims.
    forges: Want<dyn ForgeLogins>,
    now: Now,
    state: Mutex<State>,
    resolved: broadcast::Sender<String>,
}

/// What is known about a folder now.
pub(crate) struct Known {
    pub identity: Option<RepositoryIdentity>,
    /// Whether it was looked up, and recently enough to say so.
    pub resolved: bool,
}

impl Identities {
    pub(crate) fn new(
        now: Now,
        processes: BTreeMap<OsString, OsString>,
        forges: Want<dyn ForgeLogins>,
    ) -> Arc<Self> {
        Arc::new(Self {
            resolver: Resolver::new(processes),
            forges,
            now,
            state: Mutex::default(),
            resolved: broadcast::Sender::new(CAPACITY),
        })
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn now(&self) -> i64 {
        (self.now)()
    }

    /// Each folder whose lookup ends from now on.
    pub(crate) fn subscribe(&self) -> broadcast::Receiver<String> {
        self.resolved.subscribe()
    }

    /// What is known about `root`, without asking for more (`peek`).
    pub(crate) fn peek(&self, root: &str) -> Known {
        let now = self.now();
        let entry = self.state().entries.get(root).cloned();
        let resolved = entry.as_ref().is_some_and(|entry| {
            entry.asked.is_some() && now - entry.ended < RESOLVED_MS && !entry.outdated(root)
        });
        Known {
            identity: entry.and_then(|entry| entry.identity),
            resolved,
        }
    }

    /// What `root` is a checkout of, waiting for git when that is not known
    /// yet (`RepositoryIdentityResolver.resolve`).
    pub(crate) async fn resolve(self: &Arc<Self>, root: &str) -> Option<RepositoryIdentity> {
        let known = self.peek(root);
        if known.resolved {
            return known.identity;
        }
        let number = {
            let mut state = self.state();
            if state.pending.contains_key(root) {
                None
            } else {
                state.next += 1;
                let number = state.next;
                state.pending.insert(root.to_owned(), number);
                Some(number)
            }
        };
        match number {
            Some(number) => {
                if self.look_up(root.to_owned(), number).await {
                    self.peek(root).identity
                } else {
                    // Invalidated while git was asked, so ask again: who waits
                    // here must not hear that there is no repository.
                    self.ask(root).await.ok().flatten()
                }
            }
            // A lookup is under way, and there is no waiting for it.
            None => self.ask(root).await.ok().flatten(),
        }
    }

    /// What git says of `root`, and the forges' logins of its host.
    async fn ask(&self, root: &str) -> Result<Option<RepositoryIdentity>, Unavailable> {
        let found = self.resolver.resolve(root).await?;
        Ok(match (found, self.forges.get()) {
            (Some(identity), Some(forges)) => Some(forges.refine(identity).await),
            (found, _) => found,
        })
    }

    /// Looks again for a folder that had no repository, and tells only of one:
    /// every run of a folder without a remote ends here
    /// (`refreshRepositoryIdentity`).
    pub(crate) async fn find_missing(self: &Arc<Self>, root: &str) {
        if self.peek(root).identity.is_some() {
            return;
        }
        if matches!(self.resolver.resolve(root).await, Ok(Some(_))) {
            self.invalidate(&[root]);
            self.resolve(root).await;
        }
    }

    /// The same, and a lookup is started if one is due (`getAvailable`).
    pub(crate) fn available(self: &Arc<Self>, root: &str) -> Known {
        let known = self.peek(root);
        let now = self.now();
        let mut state = self.state();
        let fresh = known.resolved
            || state
                .entries
                .get(root)
                .is_some_and(|entry| entry.asked.is_none() && now - entry.ended < FAILED_MS);
        if !fresh && !state.pending.contains_key(root) && state.pending.len() < CAPACITY {
            state.next += 1;
            let number = state.next;
            state.pending.insert(root.to_owned(), number);
            let identities = Arc::clone(self);
            let root = root.to_owned();
            tokio::spawn(async move { identities.look_up(root, number).await });
        }
        known
    }

    /// Asks git again, and waits, where "no repository" is older than the git
    /// config. A page decides on the first list it gets (`/new?pr=`), so the
    /// answer cannot follow.
    pub(crate) async fn refresh_outdated(&self, root: &str) {
        let number = {
            let mut state = self.state();
            let outdated = state.entries.get(root).cloned();
            if !outdated.is_some_and(|entry| entry.outdated(root)) {
                return;
            }
            state.next += 1;
            let number = state.next;
            // In place of a lookup under way, which may have read the old config.
            state.pending.insert(root.to_owned(), number);
            number
        };
        self.look_up(root.to_owned(), number).await;
    }

    /// Git's answer, if it is kept still.
    fn kept(&self, root: &str) -> Option<Entry> {
        let kept = self.state().entries.get(root).cloned();
        let now = self.now();
        kept.filter(|entry| {
            let lifetime = match entry.identity {
                Some(_) => FOUND_MS,
                None => MISSING_MS,
            };
            entry.asked.is_some_and(|asked| now - asked < lifetime) && !entry.outdated(root)
        })
    }

    /// The repository of `root`, asking git when no answer is kept
    /// (`readRepositoryIdentity`). `None` also when git does not answer.
    pub(crate) async fn read(&self, root: &str) -> Option<RepositoryIdentity> {
        match self.kept(root) {
            Some(entry) => entry.identity,
            None => self.resolver.resolve(root).await.ok().flatten(),
        }
    }

    /// Whether the answer was kept: not when the folder was invalidated
    /// meanwhile.
    async fn look_up(&self, root: String, number: u64) -> bool {
        let kept = self.kept(&root);
        // Read before git is asked, so that a change meanwhile still shows.
        let config = match &kept {
            Some(entry) => entry.config,
            None => config_stamp(&root),
        };
        let answer = match kept {
            Some(entry) => Ok((entry.identity, entry.asked)),
            None => self
                .ask(&root)
                .await
                .map(|identity| (identity, Some(self.now()))),
        };
        let ended = self.now();
        let mut state = self.state();
        // Invalidated meanwhile: what was found is about the folder as it was.
        if state.pending.get(&root) != Some(&number) {
            return false;
        }
        state.pending.remove(&root);
        let failed = answer.is_err();
        let entry = match answer {
            Ok((identity, asked)) => Entry {
                identity,
                asked,
                ended,
                config,
            },
            Err(error) => {
                tracing::warn!(%error, %root, "Failed to enrich optional project metadata");
                let identity = state.entries.get(&root).and_then(|e| e.identity.clone());
                Entry {
                    identity,
                    asked: None,
                    ended,
                    config,
                }
            }
        };
        if state.entries.len() >= CAPACITY && !state.entries.contains_key(&root) {
            let oldest = state.entries.iter().min_by_key(|(_, entry)| entry.ended);
            if let Some(oldest) = oldest.map(|(root, _)| root.clone()) {
                state.entries.remove(&oldest);
            }
        }
        state.entries.insert(root.clone(), entry);
        drop(state);
        if !failed {
            // Nobody may be listening.
            let _ = self.resolved.send(root);
        }
        true
    }

    /// Forgets what is known about folders that changed.
    pub(crate) fn invalidate(&self, roots: &[&str]) {
        let mut state = self.state();
        for root in roots {
            state.entries.remove(*root);
            state.pending.remove(*root);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::process::Command;

    use anyhow::{Result, ensure};
    use talia_prims::{Clock as _, ManualClock};

    use super::*;

    fn git(root: &Path, env: &BTreeMap<OsString, OsString>, args: &[&str]) -> Result<()> {
        let mut command = Command::new("git");
        command.args(args).current_dir(root).env_clear().envs(env);
        ensure!(command.output()?.status.success(), "git {args:?}");
        Ok(())
    }

    #[tokio::test]
    async fn a_read_answers_with_what_is_known_and_asks_for_the_rest() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let root = scratch.path().canonicalize()?;
        let env: BTreeMap<OsString, OsString> = [
            ("PATH", std::env::var_os("PATH").unwrap_or_default()),
            ("HOME", root.clone().into_os_string()),
            ("GIT_CONFIG_NOSYSTEM", "1".into()),
        ]
        .into_iter()
        .map(|(name, value)| (name.into(), value))
        .collect();
        git(&root, &env, &["init", "-q"])?;
        let url = "https://github.com/acme/widgets.git";
        git(&root, &env, &["remote", "add", "origin", url])?;
        let clock = ManualClock::at(0);
        let time = clock.clone();
        let identities = Identities::new(
            Box::new(move || time.now_millis()),
            env.clone(),
            Want::absent(),
        );
        let mut resolved = identities.subscribe();
        let folder = root.to_string_lossy().into_owned();
        let key = |known: &Known| {
            let identity = known.identity.as_ref();
            identity.map(|identity| identity.canonical_key.as_str().to_owned())
        };
        let key_of = |identity: Option<RepositoryIdentity>| {
            identity.map(|identity| identity.canonical_key.as_str().to_owned())
        };
        let widgets = Some("github.com/acme/widgets".to_owned());

        let cold = identities.available(&folder);
        assert_eq!((key(&cold), cold.resolved), (None, false));
        assert_eq!(resolved.recv().await?, folder);
        let found = identities.available(&folder);
        assert_eq!((key(&found), found.resolved), (widgets.clone(), true));

        // A minute on it is looked up again, and git's answer still serves.
        clock.set_millis(RESOLVED_MS + 1).await;
        git(&root, &env, &["remote", "remove", "origin"])?;
        let stale = identities.available(&folder);
        assert_eq!((key(&stale), stale.resolved), (widgets.clone(), false));
        assert_eq!(resolved.recv().await?, folder);
        assert_eq!(key(&identities.peek(&folder)), widgets);

        identities.invalidate(&[&folder]);
        assert_eq!(key(&identities.available(&folder)), None);
        assert_eq!(resolved.recv().await?, folder);
        let gone = identities.peek(&folder);
        assert_eq!((key(&gone), gone.resolved), (None, true));

        // A remote added at once is seen without waiting out the minute.
        git(&root, &env, &["remote", "add", "origin", url])?;
        identities.refresh_outdated(&folder).await;
        let waited = identities.peek(&folder);
        assert_eq!((key(&waited), waited.resolved), (widgets.clone(), true));
        assert_eq!(resolved.recv().await?, folder);
        identities.invalidate(&[&folder]);
        git(&root, &env, &["remote", "remove", "origin"])?;
        assert_eq!(identities.resolve(&folder).await, None);
        assert_eq!(resolved.recv().await?, folder);
        git(&root, &env, &["remote", "add", "origin", url])?;
        let asked = identities.available(&folder);
        assert!(!asked.resolved);
        assert_eq!(resolved.recv().await?, folder);
        assert_eq!(key(&identities.peek(&folder)), widgets);
        assert_eq!(key_of(identities.read(&folder).await), widgets);
        Ok(())
    }

    /// A login that says every unknown host is GitLab.
    struct Gitlab;

    #[async_trait::async_trait]
    impl ForgeLogins for Gitlab {
        async fn refine(&self, mut identity: RepositoryIdentity) -> RepositoryIdentity {
            identity.provider = serde_json::from_value("gitlab".into()).ok();
            identity
        }
    }

    /// A forge's login asked while the folder changes under the lookup.
    #[derive(Default)]
    struct Changing {
        identities: std::sync::OnceLock<(std::sync::Weak<Identities>, String)>,
        changed: std::sync::atomic::AtomicBool,
    }

    #[async_trait::async_trait]
    impl ForgeLogins for Changing {
        async fn refine(&self, identity: RepositoryIdentity) -> RepositoryIdentity {
            let once = !self.changed.swap(true, std::sync::atomic::Ordering::SeqCst);
            if let Some((identities, folder)) = self.identities.get().filter(|_| once)
                && let Some(identities) = identities.upgrade()
            {
                identities.invalidate(&[folder]);
            }
            identity
        }
    }

    #[tokio::test]
    async fn a_folder_that_changes_during_its_lookup_is_looked_up_again() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let root = scratch.path().canonicalize()?;
        let env: BTreeMap<OsString, OsString> = [
            ("PATH", std::env::var_os("PATH").unwrap_or_default()),
            ("HOME", root.clone().into_os_string()),
            ("GIT_CONFIG_NOSYSTEM", "1".into()),
        ]
        .into_iter()
        .map(|(name, value)| (name.into(), value))
        .collect();
        git(&root, &env, &["init", "-q"])?;
        let url = "https://github.com/acme/widgets.git";
        git(&root, &env, &["remote", "add", "origin", url])?;
        let changing = Arc::new(Changing::default());
        let forges: Arc<dyn ForgeLogins> = changing.clone();
        let identities = Identities::new(Box::new(|| 0), env, Want::ready(forges));
        let folder = root.to_string_lossy().into_owned();
        let watched = (Arc::downgrade(&identities), folder.clone());
        ensure!(changing.identities.set(watched).is_ok(), "set twice");
        assert!(identities.resolve(&folder).await.is_some());
        assert!(changing.changed.load(std::sync::atomic::Ordering::SeqCst));
        Ok(())
    }

    #[tokio::test]
    async fn a_first_remote_is_looked_for_and_told_with_its_forge() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let root = scratch.path().canonicalize()?;
        let env: BTreeMap<OsString, OsString> = [
            ("PATH", std::env::var_os("PATH").unwrap_or_default()),
            ("HOME", root.clone().into_os_string()),
            ("GIT_CONFIG_NOSYSTEM", "1".into()),
        ]
        .into_iter()
        .map(|(name, value)| (name.into(), value))
        .collect();
        git(&root, &env, &["init", "-q"])?;
        let forges: Arc<dyn ForgeLogins> = Arc::new(Gitlab);
        let identities = Identities::new(Box::new(|| 0), env.clone(), Want::ready(forges));
        let mut resolved = identities.subscribe();
        let folder = root.to_string_lossy().into_owned();
        assert_eq!(identities.resolve(&folder).await, None);
        assert_eq!(resolved.recv().await?, folder);

        // Nobody is told of what is still missing.
        identities.find_missing(&folder).await;
        assert!(resolved.try_recv().is_err());

        let url = "https://code.example.test/acme/widgets.git";
        git(&root, &env, &["remote", "add", "origin", url])?;
        identities.find_missing(&folder).await;
        assert_eq!(resolved.try_recv()?, folder);
        let found = identities.peek(&folder).identity;
        let provider = found.and_then(|identity| identity.provider);
        let provider = serde_json::to_value(provider)?;
        assert_eq!(provider, "gitlab");
        Ok(())
    }
}

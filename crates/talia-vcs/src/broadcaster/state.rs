//! What the broadcaster remembers of each folder, and who follows it. All of
//! it is behind one lock that is never held across a git command.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use sha2::{Digest as _, Sha256};
use talia_contracts_rpc::{VcsStatusLocalResult, VcsStatusRemoteResult};
use tokio::sync::{Notify, mpsc, watch};
use tokio::task::AbortHandle;

/// Folders whose status is kept although nobody follows them.
const CACHE_CAPACITY: usize = 256;
/// A subscriber this many changes behind gets the present state instead.
const MAX_PENDING_CHANGES: usize = 16;

/// The local part of a status. Never changed once read, so all subscribers of a
/// folder share it.
#[derive(Debug)]
pub(crate) struct LocalStatus {
    pub value: VcsStatusLocalResult,
    compact: OnceLock<VcsStatusLocalResult>,
}

fn files_digest(local: &VcsStatusLocalResult) -> Option<String> {
    let files = &local.working_tree.files;
    if files.is_empty() {
        return None;
    }
    let files: Vec<_> = files
        .iter()
        .map(|file| (&file.path, file.insertions, file.deletions))
        .collect();
    let digest = Sha256::digest(talia_json::to_string(&files).ok()?);
    Some(digest[..16].iter().map(|b| format!("{b:02x}")).collect())
}

impl LocalStatus {
    pub fn new(value: VcsStatusLocalResult) -> Self {
        Self {
            value,
            compact: OnceLock::new(),
        }
    }

    pub fn branch(&self) -> Option<&str> {
        self.value.ref_name.as_deref()
    }

    /// Without the list of changed files, for clients that only count them.
    pub fn compact(&self) -> &VcsStatusLocalResult {
        self.compact.get_or_init(|| {
            let mut compact = self.value.clone();
            let tree = &mut compact.working_tree;
            tree.file_count = Some(Some(tree.files.len() as u64));
            tree.files_digest = files_digest(&self.value)
                .and_then(|digest| digest.try_into().ok())
                .map(Some);
            tree.files_omitted = Some(Some(true));
            tree.files.clear();
            compact
        })
    }
}

#[derive(Clone)]
pub(super) struct CachedLocal {
    pub status: Arc<LocalStatus>,
    pub with_totals: bool,
}

pub(super) type Remote = Option<Arc<VcsStatusRemoteResult>>;

/// `value` is null for a folder that was read and has no repository.
#[derive(Clone)]
pub(super) struct CachedRemote {
    pub branch: Option<String>,
    pub value: Remote,
    /// Another read has another number, even if it found the same.
    pub read: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Branch {
    pub ref_name: Option<String>,
    pub is_repo: bool,
}

/// A folder was found on another branch than it was before, or looked at for
/// the first time (`streamBranchChanges`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BranchChange {
    /// The real path of the folder.
    pub cwd: String,
    pub ref_name: Option<String>,
}

/// Where one folder's branch changes go.
struct Followed {
    cwd: String,
    changes: mpsc::UnboundedSender<BranchChange>,
}

#[derive(Clone)]
pub(super) enum StatusChange {
    Local(Arc<LocalStatus>),
    Remote(Remote),
}

/// The present state, which a subscriber that fell behind is sent.
#[derive(Clone)]
pub(super) struct StatusParts {
    pub local: Arc<LocalStatus>,
    pub remote: Remote,
}

pub(super) trait Change: Clone {
    type Latest;
    fn apply(self, latest: &mut Self::Latest);
}

impl Change for StatusChange {
    type Latest = StatusParts;

    fn apply(self, latest: &mut StatusParts) {
        match self {
            Self::Local(local) => latest.local = local,
            Self::Remote(remote) => latest.remote = remote,
        }
    }
}

impl Change for Branch {
    type Latest = Branch;

    fn apply(self, latest: &mut Branch) {
        *latest = self;
    }
}

struct Pending<C: Change> {
    recent: VecDeque<C>,
    overflowed: bool,
    latest: C::Latest,
}

/// What a subscriber has not been sent yet. A client that stops reading keeps
/// a bounded backlog.
pub(super) struct Mailbox<C: Change> {
    pending: Mutex<Pending<C>>,
    wake: Notify,
}

pub(super) enum Mail<C: Change> {
    Changes(Vec<C>),
    /// Too many: this is how things are now.
    CaughtUp(C::Latest),
}

impl<C: Change> Mailbox<C>
where
    C::Latest: Clone,
{
    pub fn new(latest: C::Latest) -> Self {
        Self {
            pending: Mutex::new(Pending {
                recent: VecDeque::new(),
                overflowed: false,
                latest,
            }),
            wake: Notify::new(),
        }
    }

    fn push(&self, change: C) {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        change.clone().apply(&mut pending.latest);
        pending.recent.push_back(change);
        if pending.recent.len() > MAX_PENDING_CHANGES {
            pending.recent.pop_front();
            pending.overflowed = true;
        }
        drop(pending);
        self.wake.notify_one();
    }

    fn take(&self) -> Option<Mail<C>> {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        let recent: Vec<C> = pending.recent.drain(..).collect();
        if std::mem::take(&mut pending.overflowed) {
            return Some(Mail::CaughtUp(pending.latest.clone()));
        }
        (!recent.is_empty()).then_some(Mail::Changes(recent))
    }

    /// Waits for changes. One subscriber reads a mailbox.
    pub async fn next(&self) -> Mail<C> {
        loop {
            if let Some(mail) = self.take() {
                return mail;
            }
            self.wake.notified().await;
        }
    }
}

pub(super) struct HeadWatch {
    pub id: u64,
    pub count: usize,
    /// `HEAD` itself is watched, so a branch read under it stays true.
    pub watching: bool,
    /// It ended by itself, say before there was a repository. The next
    /// subscriber starts it again for everyone.
    pub finished: bool,
    /// Closed once subscribers need not wait for it.
    pub ready: watch::Receiver<()>,
    pub task: Option<AbortHandle>,
}

pub(super) struct Poller {
    pub count: usize,
    /// The folders as clients named them, which decide about pulling.
    pub demand: HashMap<String, usize>,
    pub task: AbortHandle,
}

/// The outcome of a local refresh, for those that asked before it started.
pub(super) struct LocalRefresh {
    pub started: u64,
    pub local: CachedLocal,
}

struct Published {
    branch: Branch,
    observation: u64,
}

/// The subscribers of one stream of a folder, by id.
pub(super) type Mailboxes<C> = Vec<(u64, Arc<Mailbox<C>>)>;

#[derive(Default)]
pub(super) struct Folder {
    pub local: Option<CachedLocal>,
    pub remote: Option<CachedRemote>,
    pub refreshed: Option<LocalRefresh>,
    branch: Option<Published>,
    followed: Option<Followed>,
    /// Subscribers of the full status.
    pub detailed: usize,
    /// Who shows the totals of the whole branch, which cost more to read.
    pub totals: usize,
    /// Reads that will write `remote`.
    pub remote_reads: usize,
    pub watch: Option<HeadWatch>,
    pub poller: Option<Poller>,
    /// The watch under which the cached branch was last found to be right.
    pub confirmed_under: Option<u64>,
    /// Counts what happened to `HEAD`, so that a read a checkout overtook does
    /// not count as confirmed.
    pub head_generation: u64,
    /// Counts what was published, so an idle poller can tell nothing moved.
    pub activity: u64,
    pub status_mail: Mailboxes<StatusChange>,
    pub branch_mail: Mailboxes<Branch>,
    used: u64,
}

impl Folder {
    fn is_held(&self) -> bool {
        self.detailed > 0
            || self.totals > 0
            || self.remote_reads > 0
            || self.watch.is_some()
            || self.poller.is_some()
            || !self.branch_mail.is_empty()
    }

    fn publish(&mut self, change: &StatusChange) {
        self.activity += 1;
        for (_, mailbox) in &self.status_mail {
            mailbox.push(change.clone());
        }
    }

    /// A slow read of everything must not replace a newer look at `HEAD`.
    pub fn publish_branch(&mut self, branch: Branch, observation: u64) {
        match &mut self.branch {
            Some(known) if known.observation > observation => return,
            Some(known) if known.branch == branch => {
                known.observation = observation;
                return;
            }
            _ => {}
        }
        self.activity += 1;
        for (_, mailbox) in &self.branch_mail {
            mailbox.push(branch.clone());
        }
        if let Some(followed) = &self.followed {
            // Nobody listens in a server that dispatches no commands.
            let _ = followed.changes.send(BranchChange {
                cwd: followed.cwd.clone(),
                ref_name: branch.ref_name.clone(),
            });
        }
        self.branch = Some(Published {
            branch,
            observation,
        });
    }

    pub fn branch(&self) -> Option<Branch> {
        self.branch.as_ref().map(|known| known.branch.clone())
    }

    pub fn set_local(&mut self, local: CachedLocal, observation: u64, publish: bool) {
        let status = Arc::clone(&local.status);
        let cleared = self
            .remote
            .take_if(|remote| remote.branch.as_deref() != status.branch())
            .is_some();
        let changed = self
            .local
            .as_ref()
            .is_none_or(|known| known.status.value != status.value);
        self.local = Some(local);
        let branch = Branch {
            ref_name: status.branch().map(str::to_owned),
            is_repo: status.value.is_repo,
        };
        self.publish_branch(branch, observation);
        if publish && cleared {
            self.publish(&StatusChange::Remote(None));
        }
        if publish && changed {
            self.publish(&StatusChange::Local(status));
        }
    }

    /// Keeps it only if it is about the branch that is checked out now.
    pub fn set_remote(&mut self, remote: Option<CachedRemote>) {
        let next = remote.filter(|remote| {
            self.local
                .as_ref()
                .is_some_and(|local| local.status.branch() == remote.branch.as_deref())
        });
        let changed = self.remote.as_ref().map(|remote| &remote.value)
            != next.as_ref().map(|remote| &remote.value);
        let value = next.as_ref().and_then(|remote| remote.value.clone());
        self.remote = next;
        if changed {
            self.publish(&StatusChange::Remote(value));
        }
    }

    pub fn parts(&self) -> Option<StatusParts> {
        Some(StatusParts {
            local: Arc::clone(&self.local.as_ref()?.status),
            remote: self.remote.as_ref().and_then(|remote| remote.value.clone()),
        })
    }
}

#[derive(Default)]
pub(super) struct State {
    pub folders: HashMap<String, Folder>,
    counter: u64,
    /// Every folder's branch changes, whether somebody subscribes or not.
    changes: Option<mpsc::UnboundedSender<BranchChange>>,
}

impl State {
    pub fn followed_by(changes: mpsc::UnboundedSender<BranchChange>) -> Self {
        Self {
            changes: Some(changes),
            ..Self::default()
        }
    }

    /// Grows with every call. Also what requests and reads are ordered by.
    pub fn next(&mut self) -> u64 {
        self.counter += 1;
        self.counter
    }

    pub fn now(&self) -> u64 {
        self.counter
    }

    pub fn folder(&mut self, cwd: &str) -> &mut Folder {
        let used = self.next();
        if !self.folders.contains_key(cwd) {
            self.trim();
        }
        let changes = &self.changes;
        let folder = self
            .folders
            .entry(cwd.to_owned())
            .or_insert_with(|| Folder {
                followed: changes.clone().map(|changes| Followed {
                    cwd: cwd.to_owned(),
                    changes,
                }),
                ..Folder::default()
            });
        folder.used = used;
        folder
    }

    /// Forgets the folders longest unused that nobody holds.
    pub fn trim(&mut self) {
        while self.folders.len() > CACHE_CAPACITY {
            let oldest = self
                .folders
                .iter()
                .filter(|(_, folder)| !folder.is_held())
                .min_by_key(|(_, folder)| folder.used)
                .map(|(cwd, _)| cwd.clone());
            match oldest {
                Some(cwd) => self.folders.remove(&cwd),
                None => return,
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn branch(name: &str) -> Branch {
        Branch {
            ref_name: Some(name.to_owned()),
            is_repo: true,
        }
    }

    #[tokio::test]
    async fn who_falls_far_behind_gets_the_present_state() {
        let mailbox = Mailbox::<Branch>::new(branch("main"));
        for n in 0..MAX_PENDING_CHANGES {
            mailbox.push(branch(&n.to_string()));
        }
        assert!(matches!(mailbox.next().await, Mail::Changes(all) if all.len() == 16));
        for n in 0..=MAX_PENDING_CHANGES {
            mailbox.push(branch(&n.to_string()));
        }
        assert!(matches!(mailbox.next().await, Mail::CaughtUp(now) if now == branch("16")));
        mailbox.push(branch("next"));
        assert!(matches!(mailbox.next().await, Mail::Changes(all) if all == [branch("next")]));
    }

    #[test]
    fn an_older_look_at_head_does_not_undo_a_newer_one() {
        let mut folder = Folder::default();
        folder.publish_branch(branch("new"), 2);
        folder.publish_branch(branch("old"), 1);
        assert_eq!(folder.branch(), Some(branch("new")));
    }

    #[test]
    fn folders_somebody_holds_are_kept() {
        let mut state = State::default();
        state.folder("held").detailed = 1;
        for n in 0..CACHE_CAPACITY * 2 {
            state.folder(&n.to_string());
        }
        assert!(state.folders.contains_key("held"));
        assert!(state.folders.len() <= CACHE_CAPACITY + 1);
    }
}

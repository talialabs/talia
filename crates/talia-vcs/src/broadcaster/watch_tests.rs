//! What becomes of a followed folder when its git folder is replaced, when the
//! system drops events, and when a refresh panics.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use talia_git::{GitDriver, GitSettings};
use talia_kernel::testing::CountingUuids;
use talia_prims::clock::Sleep;
use talia_prims::{Clock, ManualClock, SystemClock};
use tokio::sync::mpsc;

use super::state::BranchChange;
use super::{Broadcaster, Policy};
use crate::leases::Leases;
use crate::watch::hanging;
use crate::workflow::Workflow;

/// Far beyond what an event and a read of a checkout take.
const LIMIT: Duration = Duration::from_secs(20);

/// Short pauses end at once; long ones, the limits on commands, never do.
struct Impatient(SystemClock);

impl Clock for Impatient {
    fn now_millis(&self) -> i64 {
        self.0.now_millis()
    }

    fn monotonic(&self) -> Duration {
        self.0.monotonic()
    }

    fn sleep(&self, duration: Duration) -> Sleep {
        if duration > Duration::from_secs(1) {
            return Box::pin(std::future::pending());
        }
        Box::pin(tokio::task::yield_now())
    }
}

/// Fetches nothing and pulls nothing. Set, it panics at the next refresh.
#[derive(Default)]
struct Quiet(AtomicBool);

#[async_trait]
impl Policy for Quiet {
    fn fetch_interval(&self) -> Duration {
        assert!(!self.0.swap(false, Ordering::SeqCst), "asked to panic");
        Duration::ZERO
    }

    async fn auto_pull(&self, _: &str) -> bool {
        false
    }

    async fn run_works_in(&self, _: &str) -> bool {
        false
    }

    fn may_poll(&self, _: &str) -> bool {
        false
    }

    fn may_work(&self) -> bool {
        false
    }
}

struct Checkout {
    top: tempfile::TempDir,
    folder: PathBuf,
    policy: Arc<Quiet>,
    broadcaster: Broadcaster,
    changes: mpsc::UnboundedReceiver<BranchChange>,
}

impl Checkout {
    /// An empty folder, and nothing of the machine's `git` settings.
    fn new() -> Self {
        let top = tempfile::tempdir().unwrap();
        let folder = top.path().canonicalize().unwrap().join("repo");
        std::fs::create_dir(&folder).unwrap();
        let git = GitDriver::new(
            GitSettings::new(environment(top.path()).into_iter().collect()),
            Arc::new(CountingUuids::default()),
        );
        let policy = Arc::new(Quiet::default());
        let broadcaster = Broadcaster::new(
            Workflow::new(git),
            Arc::new(Impatient(SystemClock::new())),
            Arc::clone(&policy) as Arc<dyn Policy>,
            Arc::new(Leases::default()),
        );
        let changes = broadcaster.branch_changes().unwrap();
        Self {
            top,
            folder,
            policy,
            broadcaster,
            changes,
        }
    }

    fn sh(&self, line: &str) {
        let done = Command::new("sh")
            .args(["-euc", line])
            .current_dir(&self.folder)
            .env_clear()
            .envs(environment(self.top.path()))
            .output()
            .unwrap();
        assert!(done.status.success(), "{line}: {done:?}");
    }

    fn cwd(&self) -> &str {
        self.folder.to_str().unwrap()
    }

    fn git_dir(&self) -> PathBuf {
        self.folder.join(".git")
    }

    /// Waits until the branch followed reads as `name`.
    async fn shows(&mut self, name: Option<&str>) {
        let read = async {
            while let Some(change) = self.changes.recv().await {
                if change.ref_name.as_deref() == name {
                    return;
                }
            }
        };
        let waited = tokio::time::timeout(LIMIT, read).await;
        assert!(waited.is_ok(), "the branch never read {name:?}");
    }
}

fn environment(top: &Path) -> Vec<(std::ffi::OsString, std::ffi::OsString)> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let fixed = [
        ("GIT_CONFIG_NOSYSTEM", "1"),
        ("GIT_AUTHOR_NAME", "A"),
        ("GIT_AUTHOR_EMAIL", "a@localhost"),
        ("GIT_COMMITTER_NAME", "A"),
        ("GIT_COMMITTER_EMAIL", "a@localhost"),
    ];
    let mut all: Vec<_> = fixed
        .map(|(name, value)| (name.into(), value.into()))
        .into();
    all.push(("PATH".into(), path));
    all.push(("HOME".into(), top.into()));
    all.push(("GIT_CONFIG_GLOBAL".into(), top.join("gitconfig").into()));
    all
}

const INIT: &str = "git init -q -b main && git commit -q --allow-empty -m Start";

/// As `rm -rf .git && git init` in one step, so that the new folder is there
/// whenever the old one's end is heard of.
#[tokio::test(flavor = "multi_thread")]
async fn a_git_folder_replaced_at_once_is_still_watched() {
    let mut checkout = Checkout::new();
    checkout.sh(INIT);
    let _hold = checkout.broadcaster.0.hold_watch(checkout.cwd()).await;
    checkout.sh("git switch -qc first");
    checkout.shows(Some("first")).await;

    checkout.sh("git init -q -b other ../next && git -C ../next commit -q --allow-empty -m Again");
    rustix::fs::renameat_with(
        rustix::fs::CWD,
        checkout.folder.join("../next/.git"),
        rustix::fs::CWD,
        checkout.git_dir(),
        rustix::fs::RenameFlags::EXCHANGE,
    )
    .unwrap();
    checkout.shows(Some("other")).await;
    checkout.sh("git switch -qc third");
    checkout.shows(Some("third")).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_repository_made_while_events_were_lost_is_found() {
    let mut checkout = Checkout::new();
    let _hold = checkout.broadcaster.0.hold_watch(checkout.cwd()).await;
    let folders = &checkout.broadcaster.0.folders;
    assert!(folders.deafen(&checkout.folder));
    checkout.sh(INIT);
    checkout.broadcaster.0.folders.lose();
    checkout.shows(Some("main")).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_git_folder_replaced_while_events_were_lost_is_watched_again() {
    let mut checkout = Checkout::new();
    checkout.sh(INIT);
    let _hold = checkout.broadcaster.0.hold_watch(checkout.cwd()).await;
    assert!(checkout.broadcaster.0.folders.deafen(&checkout.git_dir()));
    checkout.sh("rm -rf .git && git init -q -b other && git commit -q --allow-empty -m Again");
    checkout.broadcaster.0.folders.lose();
    checkout.shows(Some("other")).await;
    checkout.sh("git switch -qc third");
    checkout.shows(Some("third")).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_git_folder_deleted_while_events_were_lost_is_seen() {
    let mut checkout = Checkout::new();
    checkout.sh(INIT);
    let _hold = checkout.broadcaster.0.hold_watch(checkout.cwd()).await;
    checkout.sh("git switch -qc first");
    checkout.shows(Some("first")).await;
    assert!(checkout.broadcaster.0.folders.deafen(&checkout.git_dir()));
    checkout.sh("rm -rf .git");
    checkout.broadcaster.0.folders.lose();
    checkout.shows(None).await;
}

/// A checkout whose watcher can be made to hang.
struct Gated {
    checkout: Checkout,
    gate: Arc<hanging::Gate>,
    /// Of the watcher: how long it is waited for.
    patience: ManualClock,
    /// Of everything else.
    clock: ManualClock,
}

impl Gated {
    fn new() -> Self {
        let mut checkout = Checkout::new();
        checkout.sh(INIT);
        let gate = Arc::new(hanging::Gate::default());
        let (patience, clock) = (ManualClock::default(), ManualClock::default());
        let inner = Arc::get_mut(&mut checkout.broadcaster.0).unwrap();
        inner.folders = hanging::folders(&gate, Arc::new(patience.clone()));
        inner.clock = Arc::new(clock.clone());
        Self {
            checkout,
            gate,
            patience,
            clock,
        }
    }

    fn is_watched(&self) -> bool {
        let state = self.checkout.broadcaster.0.state();
        let folder = state.folders.get(self.checkout.cwd());
        folder.is_some_and(|it| it.watch.as_ref().is_some_and(|watch| watch.watching))
    }

    /// Waits, while time passes, until everything is watched.
    async fn gets_watched(&self) {
        while !self.is_watched() {
            self.clock.advance(Duration::from_secs(60)).await;
        }
    }

    /// Switches to a new branch and waits, while time passes, until it shows.
    async fn switches_to(&mut self, name: &str) {
        let clock = self.clock.clone();
        self.checkout.sh(&format!("git switch -qc {name}"));
        tokio::select! {
            () = self.checkout.shows(Some(name)) => {}
            () = async { loop { clock.advance(Duration::from_secs(60)).await } } => {}
        }
    }
}

/// As on a Mac when the watcher waits for a thread that never ends: without
/// live updates, but with everything else. They come back with the watcher, for
/// one who has followed the folder all the time.
#[test]
fn a_status_is_read_while_the_watcher_hangs() {
    hanging::on_one_thread(|| async {
        let mut gated = Gated::new();
        gated.gate.shut(true);
        let _hold = tokio::select! {
            hold = gated.checkout.broadcaster.0.hold_watch(gated.checkout.cwd()) => hold,
            () = async { loop { gated.patience.advance(talia_watch::LIMIT).await } } => unreachable!(),
        };
        gated.checkout.sh("git switch -qc first");
        let broadcaster = &gated.checkout.broadcaster;
        let read = broadcaster.refresh_status(gated.checkout.cwd(), false);
        assert!(read.await.is_ok());
        gated.checkout.shows(Some("first")).await;

        gated.gate.shut(false);
        // The first may be found by the look that follows a late watch.
        gated.switches_to("second").await;
        gated.switches_to("third").await;
    });
}

/// Events were lost and the folder is to be watched anew, which hangs: what was
/// watched before is still heard.
#[test]
fn a_watch_that_works_is_kept_while_the_next_one_hangs() {
    hanging::on_one_thread(|| async {
        let mut gated = Gated::new();
        let inner = Arc::clone(&gated.checkout.broadcaster.0);
        let _hold = inner.hold_watch(gated.checkout.cwd()).await;
        gated.gate.shut(true);
        inner.folders.lose();
        gated.switches_to("first").await;
        // Given up, and tried again.
        gated.patience.advance(talia_watch::LIMIT).await;
        gated.switches_to("second").await;
        gated.gate.shut(false);
        gated.switches_to("third").await;
        gated.switches_to("fourth").await;
        gated.gets_watched().await;
    });
}

/// As when the system has room for all folders but the last.
#[test]
fn a_folder_of_the_refs_that_is_refused_does_not_hold_up_the_others() {
    hanging::on_one_thread(|| async {
        let mut gated = Gated::new();
        let refs = gated.checkout.git_dir().join("reftable");
        std::fs::create_dir(&refs).unwrap();
        gated.gate.refuse(Some(&refs));
        let inner = Arc::clone(&gated.checkout.broadcaster.0);
        let _hold = inner.hold_watch(gated.checkout.cwd()).await;
        // No time passes: it is told of, not found with a further try.
        gated.checkout.sh("git switch -qc first");
        gated.checkout.shows(Some("first")).await;
        assert!(!gated.is_watched());
        gated.gate.refuse(None);
        gated.gets_watched().await;
    });
}

/// One who asked during the refresh that panics, and the next to ask.
#[tokio::test]
async fn a_refresh_that_panics_holds_up_nobody() {
    let checkout = Checkout::new();
    checkout.sh(INIT);
    checkout.policy.0.store(true, Ordering::SeqCst);
    // Neither runs before the first wait below.
    let mut first = checkout.broadcaster.0.shared_refresh(checkout.cwd());
    let mut meanwhile = checkout.broadcaster.0.shared_refresh(checkout.cwd());
    for asked in [&mut first, &mut meanwhile] {
        let answer = tokio::time::timeout(LIMIT, asked.wait_for(Option::is_some)).await;
        assert!(answer.expect("an answer").is_err(), "it did not fail");
    }
    let next = checkout.broadcaster.refresh_status(checkout.cwd(), false);
    let next = tokio::time::timeout(LIMIT, next).await;
    assert!(next.expect("an answer").is_ok());
}

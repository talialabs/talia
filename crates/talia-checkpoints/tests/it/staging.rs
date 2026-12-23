//! A folder that git cannot stage within the time of a capture.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use talia_checkpoints::Checkpoints;
use talia_contracts::stored;
use talia_kernel::CheckpointScopes;
use talia_kernel::testing::FakeSink;
use talia_prims::ManualClock;

use crate::races::{SCOPE, after_the_run, baseline};
use crate::support::{Place, Server, env};

/// What `git add` may take, and what it may take in the background.
const CAPTURE: Duration = Duration::from_secs(30);
const PREPARATION: Duration = Duration::from_secs(5 * 60);

struct Slow {
    place: Place,
    clock: Arc<ManualClock>,
    checkpoints: Checkpoints,
    server: Server,
}

impl Slow {
    /// While `slow` exists, each `git add` waits until somebody writes to `gate`.
    fn new() -> Self {
        let place = Place::with_commit();
        let root = place.root.display();
        let git = place.root.join("slow-git");
        let script = format!(
            "#!/bin/sh\ncase \" $* \" in *\" add -A \"*) if [ -e {root}/slow ]; then \
             echo $$ >> {root}/adds; read _ < {root}/gate; fi;; esac\nexec git \"$@\"\n",
        );
        std::fs::write(&git, script).unwrap();
        std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).unwrap();
        place.sh(".", "mkfifo gate; touch slow adds; echo big > repo/big.txt");
        let (env, clock) = env();
        let checkpoints = place.checkpoints(&env, Some(git));
        let server = Server::new(env, checkpoints.clone(), after_the_run(&place));
        Self {
            place,
            clock,
            checkpoints,
            server,
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.place.root.join(name)
    }

    /// The processes that began to stage while the folder was slow.
    fn adds(&self) -> Vec<String> {
        let adds = std::fs::read_to_string(self.path("adds")).unwrap();
        adds.lines().map(str::to_owned).collect()
    }

    /// Captures the folder, and says what became of it.
    async fn capture(&mut self) -> Value {
        // It would not write the same command twice.
        self.server.sink = FakeSink::default();
        self.server.capture("run:1", SCOPE).await.unwrap();
        let events = self.server.sink.events();
        let events = events.iter().map(|it| stored::to_value(&it.event).unwrap());
        let last = { events.filter(|it| it["type"] == "checkpoint.captured") }.next_back();
        last.unwrap()["payload"]["status"].clone()
    }

    /// A capture that runs out of time, with `others` that sleep meanwhile.
    async fn capture_too_slow(&mut self, others: usize) {
        let (clock, before) = (Arc::clone(&self.clock), self.adds().len());
        let adds = self.path("adds");
        let time = async {
            until(|| std::fs::read_to_string(&adds).unwrap().lines().count() > before).await;
            until(|| clock.sleepers() > others).await;
            clock.advance(CAPTURE).await;
        };
        let (status, ()) = tokio::join!(self.capture(), time);
        assert_eq!(status, "error");
    }

    /// A capture while git stages the folder is given up, without reading it.
    async fn capture_given_up(&mut self) {
        let before = self.adds().len();
        assert_eq!(self.capture().await, "error");
        assert_eq!(self.adds().len(), before);
    }

    /// Until git stages in the background, as the process `at` of all.
    async fn is_preparing(&self, at: usize) -> String {
        until(|| self.adds().len() == at).await;
        until(|| self.clock.sleepers() == 2).await;
        self.adds().pop().unwrap()
    }

    fn sh(&self, script: &str) {
        self.place.sh("repo", script);
    }
}

async fn until(is_so: impl Fn() -> bool) {
    while !is_so() {
        tokio::task::yield_now().await;
    }
}

/// Until what a capture started in the background has begun.
async fn settle() {
    for _ in 0..10 {
        tokio::task::yield_now().await;
    }
}

fn runs(process: &str) -> bool {
    let process = std::process::Command::new("kill")
        .args(["-0", process])
        .output();
    process.unwrap().status.success()
}

fn scratch(repo: &Path) -> Vec<String> {
    let names = |folder: PathBuf| std::fs::read_dir(folder).unwrap().flatten();
    { names(repo.join(".git")).chain(names(repo.join(".git/objects"))) }
        .map(|entry| entry.file_name().into_string().unwrap())
        .filter(|name| name.contains("t3-checkpoint"))
        .collect()
}

#[tokio::test]
async fn a_folder_that_takes_minutes_to_stage_has_checkpoints_later() {
    let mut slow = Slow::new();
    let before = slow.place.files(&slow.place.repo());
    slow.capture_too_slow(0).await;
    slow.is_preparing(2).await;

    // The next turn does not wait, neither for it nor for a baseline.
    let turn = slow.checkpoints.capture_baseline(baseline(&slow.place, 0));
    turn.await.unwrap();
    assert_eq!(slow.adds().len(), 2);
    slow.capture_given_up().await;
    // Nor does the person's own git.
    slow.sh("! git cat-file -e $(git hash-object big.txt); git add a.txt; git status --short");

    let gate = slow.path("gate");
    let open = tokio::task::spawn_blocking(move || std::fs::write(gate, "\n"));
    open.await.unwrap().unwrap();
    until(|| slow.clock.sleepers() == 0 && scratch(&slow.place.repo()).is_empty()).await;
    slow.sh("test \"$(git cat-file blob $(git hash-object big.txt))\" = big");
    // The files can have changed meanwhile, so nothing else of it stays.
    assert_eq!(slow.place.files(&slow.place.repo()), before);

    slow.sh("echo since > big.txt");
    std::fs::remove_file(slow.path("slow")).unwrap();
    // The two captures that failed do not count any more.
    let turn = slow.checkpoints.capture_baseline(baseline(&slow.place, 7));
    turn.await.unwrap();
    slow.sh("git for-each-ref | grep -q 'ordinal/7$'");
    assert_eq!(slow.capture().await, "ready");
    slow.sh("test \"$(git show $(git for-each-ref --format='%(refname)' | grep 'ordinal/1$'):big.txt)\" = since");
}

#[tokio::test]
async fn one_folder_is_staged_once_until_a_capture_succeeds() {
    let mut slow = Slow::new();
    slow.capture_too_slow(0).await;
    slow.is_preparing(2).await;
    // Another turn ends meanwhile.
    slow.capture_given_up().await;
    settle().await;
    assert_eq!(slow.clock.sleepers(), 2);
    slow.clock.advance(PREPARATION).await;
    until(|| slow.clock.sleepers() == 0).await;
    // Too slow for that too, so the next would be as well.
    slow.capture_too_slow(0).await;
    settle().await;
    assert_eq!(slow.clock.sleepers(), 0);

    std::fs::remove_file(slow.path("slow")).unwrap();
    assert_eq!(slow.capture().await, "ready");
    assert_eq!(slow.adds().len(), 3);
    std::fs::write(slow.path("slow"), "").unwrap();
    slow.capture_too_slow(0).await;
    slow.is_preparing(5).await;
    slow.checkpoints.stop().await;
}

/// Also one that git would be quick about waits for no turn: the folder is left
/// alone while it is staged (`skipRepeatedCapture`).
#[tokio::test]
async fn nothing_else_reads_a_folder_that_is_staged() {
    let mut slow = Slow::new();
    slow.capture_too_slow(0).await;
    slow.is_preparing(2).await;
    std::fs::remove_file(slow.path("slow")).unwrap();
    slow.sh("echo more > more.txt");
    slow.capture_given_up().await;
    let turn = slow.checkpoints.capture_baseline(baseline(&slow.place, 7));
    turn.await.unwrap();
    slow.sh("! git for-each-ref | grep -q 'ordinal/7$'");
    slow.checkpoints.stop().await;
}

#[tokio::test]
async fn it_ends_with_the_folder_and_with_the_server() {
    let mut slow = Slow::new();
    slow.capture_too_slow(0).await;
    let git = slow.is_preparing(2).await;
    slow.checkpoints.leave_folder(&slow.path("rep")).await;
    slow.checkpoints
        .leave_folder(&slow.path("repo/below"))
        .await;
    assert!(runs(&git));
    slow.checkpoints.leave_folder(&slow.place.root).await;
    assert!(!runs(&git));
    assert_eq!(scratch(&slow.place.repo()), [""; 0]);

    // It was not too slow, so the next turn tries again.
    slow.capture_too_slow(0).await;
    let git = slow.is_preparing(4).await;
    slow.checkpoints.stop().await;
    assert!(!runs(&git));
    assert_eq!(scratch(&slow.place.repo()), [""; 0]);
    // Nothing starts in a server that stops.
    slow.capture_too_slow(0).await;
    settle().await;
    assert_eq!(slow.clock.sleepers(), 0);
    assert_eq!(slow.adds().len(), 5);
}

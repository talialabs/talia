//! What no recording shows: failures, a cancelled rollback, and what others do
//! while the agent goes back.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{Feature, Registry, ServerOptions, Want, assemble};
use talia_checkpoints::CheckpointsFeature;
use talia_contracts::{OrchestrationV2CheckpointStatus as Status, stored};
use talia_git::GIT_INDEX_LOCKED_DETAIL;
use talia_kernel::testing::{FakeSession, id};
use talia_kernel::{
    Cause, Dispatcher, EffectRequest, Env, EventSink, FolderLease, FolderLeases, FolderUser,
    KeptByUndos, MissingWorktree, ProjectFolders, Reads, ReplacedFolder, SessionError, UndoAttempt,
    WorktreeLocked, WorktreeRestore,
};
use talia_model::*;
use talia_vcs::Leases;
use tokio_util::sync::CancellationToken;

use super::execute::Accepted;
use super::world::parse;
use crate::imported::All;
use crate::restore::git_that;

pub const FAILED: &str = "The provider could not roll back this conversation. Try again; if it keeps failing, check the provider and server logs.";

impl Accepted {
    /// The message of the one `checkpoint.rollback.fail` that was sent.
    pub fn told(&self) -> Option<String> {
        let sent = self.commands.sent.lock().unwrap();
        assert!(sent.len() <= 1);
        let Command::Internal(command) = sent.first()? else {
            panic!("{sent:?}")
        };
        let InternalCommand::CheckpointRollbackFail {
            command_id,
            thread_id,
            request_id,
            message,
        } = command.as_ref()
        else {
            panic!("{sent:?}")
        };
        assert_eq!(command_id.as_str(), "command:rollback:rollback-failed");
        assert_eq!(request_id.as_str(), "command:rollback");
        assert_eq!(thread_id.as_str(), "thread:t");
        Some(message.to_string())
    }

    /// Nothing was recorded, and the folder and the refs are as before.
    fn is_untouched(&self) {
        assert!(self.written().is_empty());
        assert_eq!(self.a_txt(), "hand\n");
        assert!(self.has_late_txt());
        assert_eq!(self.refs(), [0, 1, 2, 3]);
    }

    fn events(&self, kind: &str) -> Vec<Value> {
        let events = self.written();
        let events = events.iter().map(|event| stored::to_value(event).unwrap());
        events.filter(|event| event["type"] == kind).collect()
    }
}

fn no_agent() -> Option<SessionError> {
    Some(SessionError::Failed {
        action: "open",
        id: id("provider-session:internal"),
        cause: None,
    })
}

#[tokio::test]
async fn only_the_last_attempt_tells_the_client() {
    let case = Accepted::with(
        "restores-files",
        |agent| agent.on_open = Box::new(no_agent),
        None,
    );
    let error = case.run(true).await.unwrap_err();
    assert!(error.retry);
    assert_eq!(case.told(), None);
    case.run(false).await.unwrap_err();
    // Not the id of the session.
    assert_eq!(case.told().unwrap(), FAILED);
    case.is_untouched();
}

/// What the person had is only in the ref then. Another try would save the folder
/// as it is now, and one that works would drop both.
#[tokio::test]
async fn an_undo_that_cannot_put_the_files_back_is_not_tried_again() {
    let mut case = Accepted::new("restores-files");
    let done = case.place.root.join("restored");
    let done = done.display();
    let script = format!(
        "case \" $* \" in *\" restore \"*) [ ! -e {done} ] || exit 1; touch {done};; \
         *\" clean \"*) exit 1;; esac"
    );
    let git = git_that(&case.place, &script);
    let checkpoints = case.place.checkpoints(&case.env, Some(git));
    case.checkpoints = Arc::new(checkpoints.into());
    let error = case.run(true).await.unwrap_err();
    assert!(!error.retry);
    assert_ne!(case.a_txt(), "hand\n", "it is not half done");
    let told = case.told().unwrap();
    let mut words = told.split([' ', ',']);
    let before = words.find(|word| word.starts_with("refs/")).unwrap();
    let is_kept = format!("test \"$(git show {before}:a.txt)\" = hand");
    case.place.sh("repo", &is_kept);
}

#[tokio::test]
async fn a_forbidden_mode_and_a_held_index_are_explained() {
    let why = "Your organisation does not allow full access.";
    let case = Accepted::with("restores-files", |_| {}, Some(why.to_owned()));
    case.run(false).await.unwrap_err();
    assert_eq!(case.told().unwrap(), why);
    assert!(case.agent.opened.lock().unwrap().is_empty());
    case.is_untouched();

    let case = Accepted::new("restores-files");
    let lock = case.place.repo().join(".git/index.lock");
    std::fs::write(&lock, "").unwrap();
    case.run(false).await.unwrap_err();
    assert_eq!(case.told().unwrap(), GIT_INDEX_LOCKED_DETAIL);
    std::fs::remove_file(lock).unwrap();
    case.is_untouched();
}

#[tokio::test]
async fn a_cancelled_rollback_changes_nothing_and_says_nothing() {
    for name in ["restores-files", "keeps-files"] {
        let cancel = CancellationToken::new();
        let while_opening = cancel.clone();
        let mut case = Accepted::with(
            name,
            |agent| {
                agent.on_open = Box::new(move || {
                    while_opening.cancel();
                    None
                })
            },
            None,
        );
        case.cancel = cancel;
        case.run(false).await.unwrap_err();
        assert_eq!(case.told(), None);
        case.is_untouched();
    }
}

#[tokio::test]
async fn a_thread_that_came_to_the_folder_stops_it_before_the_agent_goes_back() {
    let mut case = Accepted::new("restores-files");
    let folder = case.place.repo().join("inner");
    case.threads.users.as_mut().unwrap().push(FolderUser {
        thread_id: id("thread:new"),
        project_id: id("project:p"),
        worktree_path: Some(folder.to_str().unwrap().to_owned()),
        parent_thread_id: None,
        is_subagent: false,
        other_folders: Vec::new(),
    });
    case.run(false).await.unwrap_err();
    assert!(case.agent.opened.lock().unwrap().is_empty());
    case.is_untouched();
}

/// The server's own leases, without its database.
#[derive(Default)]
struct Folders(Leases);

#[async_trait]
impl FolderLeases for Folders {
    async fn undo(&self, worktree: &str, restores_files: bool) -> FolderLease {
        self.0.undo(worktree, restores_files).await
    }
    async fn start_turn(
        &self,
        _project_id: &ProjectId,
        worktree: Option<&str>,
    ) -> Result<FolderLease, Cause> {
        let worktree = worktree.unwrap();
        Ok(self.0.start_turn(worktree, &[worktree.to_owned()]).await)
    }
    async fn open_terminal(&self, folder: &str) -> FolderLease {
        self.0.open_terminal(folder).await
    }
}

impl Folders {
    async fn turn_in(&self, folder: &Path) -> FolderLease {
        let id = id("project:p");
        self.start_turn(&id, folder.to_str()).await.unwrap()
    }
}

/// Another thread starts in the folder when the undo has already looked for
/// others and the agent goes back.
#[tokio::test]
async fn what_another_thread_writes_while_the_agent_goes_back_stays() {
    let folders = Arc::new(Folders::default());
    let other = Arc::new(Mutex::new(None));
    let (leases, started) = (folders.clone(), other.clone());
    let place = Arc::new(std::sync::OnceLock::<std::path::PathBuf>::new());
    let folder = place.clone();
    let mut case = Accepted::with(
        "restores-files",
        |agent| {
            agent.on_open = Box::new(move || {
                let (leases, folder) = (leases.clone(), folder.get().unwrap().clone());
                let turn = tokio::spawn(async move {
                    let path = folder.to_str().unwrap();
                    let _lease = leases.start_turn(&id("project:p"), Some(path)).await;
                    let found = std::fs::read_to_string(folder.join("a.txt")).unwrap();
                    std::fs::write(folder.join("mine.txt"), "mine").unwrap();
                    found
                });
                *started.lock().unwrap() = Some(turn);
                None
            })
        },
        None,
    );
    place.set(case.place.repo()).unwrap();
    case.rollback.leases = Want::ready(folders as _);
    case.run(false).await.unwrap();
    let turn = other.lock().unwrap().take().unwrap();
    // It began with the files as they were put back.
    assert_ne!(turn.await.unwrap(), "hand\n");
    assert!(case.place.repo().join("mine.txt").exists());
}

/// It touches no files, and the agent can be slow.
#[tokio::test]
async fn a_rewind_of_the_conversation_alone_passes_a_turn_in_a_folder_below() {
    let folders = Arc::new(Folders::default());
    let mut case = Accepted::new("keeps-files");
    case.rollback.leases = Want::ready(folders.clone() as _);
    let repo = case.place.repo();
    let _turn = folders.turn_in(&repo.join("inner")).await;
    case.run(false).await.unwrap();
}

#[tokio::test]
async fn an_undo_that_is_cancelled_while_it_waits_for_a_turn_changes_nothing() {
    let folders = Arc::new(Folders::default());
    let mut case = Accepted::new("restores-files");
    case.rollback.leases = Want::ready(folders.clone() as _);
    let repo = case.place.repo();
    let turn = folders.turn_in(&repo).await;
    let (undone, ()) = tokio::join!(case.run(false), async {
        until(|| folders.0.waiting() > 0).await;
        case.cancel.cancel();
    });
    undone.unwrap_err();
    assert_eq!(case.told(), None);
    case.is_untouched();
    drop(turn);
    // It left nothing behind.
    drop(folders.0.undo(repo.to_str().unwrap(), true).await);
}

/// The server stopped after the commit and before the end of the effect, which
/// runs again when it starts. The person worked in the folder meanwhile.
#[tokio::test]
async fn an_undo_that_is_recorded_only_cleans_up_when_it_runs_again() {
    let case = Accepted::new("restores-files");
    case.run(true).await.unwrap();
    assert_ne!(case.a_txt(), "hand\n");
    let events = case.written().len();
    let last = case.threads.main().checkpoints;
    let last = { last.iter() }.find(|it| it.ordinal_within_scope == 3);
    let name = last.unwrap().r#ref.to_string();
    case.threads.change(|records| {
        for run in records.runs.iter_mut().filter(|run| run.ordinal > 1) {
            run.status = RunStatus::RolledBack;
        }
        for checkpoint in &mut records.checkpoints {
            if checkpoint.ordinal_within_scope > 1 {
                checkpoint.status = Status::Stale;
            }
        }
    });
    let work = format!("echo since > a.txt; echo new > new.txt; git update-ref {name} HEAD");
    case.place.sh("repo", &work);
    case.run(true).await.unwrap();
    assert_eq!(case.a_txt(), "since\n");
    assert!(case.place.repo().join("new.txt").exists());
    // The next turn's baseline would be that of the discarded one.
    assert_eq!(case.refs(), [0, 1]);
    assert_eq!(case.agent.opened.lock().unwrap().len(), 1);
    assert_eq!(case.written().len(), events);
}

/// An earlier attempt was killed in the middle, and this one does not come as far.
#[tokio::test]
async fn an_undo_that_fails_later_says_what_an_earlier_attempt_left() {
    let case = Accepted::with(
        "restores-files",
        |agent| agent.on_open = Box::new(no_agent),
        None,
    );
    let first = case.threads.main().checkpoints[0].r#ref.to_string();
    let before = talia_git::pre_rewind_ref(&first);
    let leave = format!("git update-ref {before} HEAD; git update-ref {before}-2 HEAD");
    case.place.sh("repo", &leave);
    case.run(false).await.unwrap_err();
    let told = case.told().unwrap();
    let expected = format!("{FAILED} An earlier attempt was interrupted");
    assert!(told.starts_with(&expected), "{told}");
    assert!(
        told.contains(&format!(" under {before} and {before}-2, there")),
        "{told}"
    );

    case.commands.sent.lock().unwrap().clear();
    let done = talia_git::rewound_ref(&first, "command:rollback");
    case.place
        .sh("repo", &format!("git update-ref {done} HEAD"));
    case.run(false).await.unwrap_err();
    let expected = format!("{FAILED} The files are already back as they were then.");
    assert_eq!(case.told().unwrap(), expected);
}

/// While the undo waits for its folder, the thread goes to another one.
struct Moving(Folders, super::world::Threads, String, Mutex<Vec<String>>);

#[async_trait]
impl FolderLeases for Moving {
    async fn undo(&self, worktree: &str, restores_files: bool) -> FolderLease {
        self.3.lock().unwrap().push(worktree.to_owned());
        let to = parse(&json!(self.2));
        self.1
            .change(|records| records.thread.worktree_path = Some(to));
        self.0.undo(worktree, restores_files).await
    }
    async fn start_turn(&self, _: &ProjectId, _: Option<&str>) -> Result<FolderLease, Cause> {
        panic!("not a turn")
    }
    async fn open_terminal(&self, _: &str) -> FolderLease {
        panic!("not a terminal")
    }
}

#[tokio::test]
async fn an_undo_reserves_the_folder_that_the_thread_has_after_the_wait() {
    let mut case = Accepted::new("keeps-files");
    let repo = case.place.repo().to_str().unwrap().to_owned();
    let before = format!("{repo}-before");
    let path = parse(&json!(before));
    { &case.threads }.change(|records| records.thread.worktree_path = Some(path));
    let moving = Moving(
        Folders::default(),
        case.threads.clone(),
        repo.clone(),
        Mutex::default(),
    );
    let moving = Arc::new(moving);
    case.rollback.leases = Want::ready(moving.clone() as _);
    case.run(false).await.unwrap();
    assert_eq!(*moving.3.lock().unwrap(), [before, repo]);
}

async fn until(is_so: impl Fn() -> bool) {
    while !is_so() {
        tokio::task::yield_now().await;
    }
}

/// The engine does that when its thread was deleted and git is slow.
#[tokio::test]
async fn an_undo_that_is_dropped_keeps_the_folder_until_it_is_whole() {
    let folders = Arc::new(Folders::default());
    let mut case = Accepted::new("restores-files");
    case.rollback.leases = Want::ready(folders.clone() as _);
    let (reached, go) = (case.place.root.join("reached"), case.place.root.join("go"));
    // The tracked files are back when git cleans.
    let script = format!(
        "case \" $* \" in *\" clean \"*) if [ -p {go} ]; then echo > {reached}; read -r _ < {go}; rm {go}; fi;; esac",
        reached = reached.display(),
        go = go.display()
    );
    case.place.sh(".", "mkfifo go");
    let git = git_that(&case.place, &script);
    let checkpoints = case.place.checkpoints(&case.env, Some(git));
    case.checkpoints = Arc::new(checkpoints.into());
    tokio::select! {
        biased;
        _ = case.run(false) => panic!("it is not halfway"),
        () = until(|| reached.exists()) => {}
    }
    let repo = case.place.repo();
    assert!(case.has_late_txt());
    tokio::select! {
        biased;
        _ = folders.turn_in(&repo) => panic!("the folder is free"),
        () = until(|| folders.0.waiting() > 0) => {}
    }
    tokio::fs::write(&go, "\n").await.unwrap();
    drop(folders.turn_in(&repo).await);
    assert_ne!(case.a_txt(), "hand\n");
    assert!(!case.has_late_txt());
}

/// The thread's worktree is gone, or only files are left of it. Notes what
/// happens to it. The last is how many folders an undo that works keeps.
struct Missing(MissingWorktree, Arc<Mutex<Vec<&'static str>>>, usize);

struct Left(Arc<Mutex<Vec<&'static str>>>);

#[async_trait]
impl WorktreeRestore for Missing {
    async fn removed(&self, _: &Thread) -> Option<String> {
        None
    }
    async fn restore(&self, _: &Thread) -> Result<(), Cause> {
        panic!("not for an undo")
    }
    async fn set_up(&self, _: &Thread) -> Result<bool, Cause> {
        panic!("not for an undo")
    }
    async fn missing_for_undo(&self, _: &Thread, _: bool) -> Option<MissingWorktree> {
        Some(self.0)
    }
    async fn make_again_for_undo(
        &self,
        _: &Thread,
        missing: MissingWorktree,
        _: Option<Arc<FolderLease>>,
        _: UndoAttempt,
    ) -> Result<Option<Box<dyn ReplacedFolder>>, Cause> {
        self.1.lock().unwrap().push("made");
        let left = || Box::new(Left(self.1.clone())) as Box<dyn ReplacedFolder>;
        let has_left = matches!(
            missing,
            MissingWorktree::Leftover | MissingWorktree::SetAside
        );
        Ok(has_left.then(left))
    }
    async fn kept_by_undos(
        &self,
        _: &Thread,
        request: &CommandId,
        only_new: bool,
        most: usize,
    ) -> KeptByUndos {
        assert_eq!(request.as_str(), "command:rollback");
        let notes = self.1.lock().unwrap();
        let count = if self.2 > 0 {
            // They are told of once the undo is over with the folders.
            assert!(only_new && notes.contains(&"discarded"));
            self.2
        } else {
            usize::from(notes.contains(&"dropped") && !notes.contains(&"discarded"))
        };
        let folder = |nth| format!("/made/up/.replaced-one-{nth}");
        KeptByUndos {
            named: (1..=count.min(most)).map(folder).collect(),
            more: count.saturating_sub(most),
        }
    }
}

#[async_trait]
impl ReplacedFolder for Left {
    async fn merge(&mut self) {
        self.0.lock().unwrap().push("merged");
    }
    async fn discard(self: Box<Self>) {
        self.0.lock().unwrap().push("discarded");
    }
}

impl Drop for Left {
    fn drop(&mut self) {
        self.0.lock().unwrap().push("dropped");
    }
}

/// What is noted, with "opened" for the agent.
fn missing(
    missing: MissingWorktree,
    opens: bool,
    change: impl FnOnce(&mut super::world::Agent),
) -> (Accepted, Arc<Mutex<Vec<&'static str>>>) {
    let notes = Arc::new(Mutex::new(Vec::new()));
    let opened = notes.clone();
    let change = |agent: &mut super::world::Agent| {
        agent.on_open = Box::new(move || {
            opened.lock().unwrap().push("opened");
            if opens { None } else { no_agent() }
        });
        change(agent);
    };
    let mut case = Accepted::with("restores-files", change, None);
    case.rollback.worktrees = Want::ready(Arc::new(Missing(missing, notes.clone(), 0)) as _);
    (case, notes)
}

struct Locked;

#[async_trait]
impl WorktreeRestore for Locked {
    async fn removed(&self, _: &Thread) -> Option<String> {
        None
    }
    async fn restore(&self, _: &Thread) -> Result<(), Cause> {
        panic!("not for an undo")
    }
    async fn set_up(&self, _: &Thread) -> Result<bool, Cause> {
        panic!("not for an undo")
    }
    async fn missing_for_undo(&self, _: &Thread, _: bool) -> Option<MissingWorktree> {
        Some(MissingWorktree::Gone)
    }
    async fn make_again_for_undo(
        &self,
        _: &Thread,
        _: MissingWorktree,
        _: Option<Arc<FolderLease>>,
        _: UndoAttempt,
    ) -> Result<Option<Box<dyn ReplacedFolder>>, Cause> {
        Err(Arc::new(WorktreeLocked("what to do".to_owned())))
    }
}

#[tokio::test]
async fn a_lock_that_only_a_person_can_remove_is_explained() {
    let mut case = Accepted::new("restores-files");
    case.rollback.worktrees = Want::ready(Arc::new(Locked) as _);
    case.run(false).await.unwrap_err();
    assert_eq!(case.told().unwrap(), "what to do");
    case.is_untouched();
}

#[tokio::test]
async fn a_worktree_that_is_gone_is_there_before_the_agent() {
    let (case, notes) = missing(MissingWorktree::Gone, true, |_| {});
    case.run(false).await.unwrap();
    assert_eq!(*notes.lock().unwrap(), ["made", "opened"]);
}

/// The project of a thread whose folder is a real worktree of it.
struct Project {
    root: PathBuf,
    worktree: PathBuf,
    git: BTreeMap<OsString, OsString>,
    /// What is found when the worktree has no `.git`.
    missing: MissingWorktree,
}

impl Project {
    fn git(&self, args: &[&str]) -> String {
        let mut git = std::process::Command::new("git");
        let git = git.args(args).current_dir(&self.root);
        let done = git.env_clear().envs(&self.git).output().unwrap();
        assert!(done.status.success(), "{args:?}: {done:?}");
        String::from_utf8(done.stdout).unwrap()
    }
}

#[async_trait]
impl ProjectFolders for Project {
    async fn workspace_root(&self, _: &ProjectId) -> Result<Option<String>, Cause> {
        Ok(Some(self.root.to_str().unwrap().to_owned()))
    }
}

#[async_trait]
impl WorktreeRestore for Project {
    async fn removed(&self, _: &Thread) -> Option<String> {
        panic!("not for an undo")
    }
    async fn restore(&self, _: &Thread) -> Result<(), Cause> {
        panic!("not for an undo")
    }
    async fn set_up(&self, _: &Thread) -> Result<bool, Cause> {
        panic!("not for an undo")
    }
    async fn missing_for_undo(&self, _: &Thread, _: bool) -> Option<MissingWorktree> {
        match (self.worktree.join(".git").exists(), self.missing) {
            (false, missing) => Some(missing),
            // Of a task it is only seen later that nothing is missing.
            (true, MissingWorktree::OfTask { .. }) => {
                Some(MissingWorktree::OfTask { is_own_gone: false })
            }
            (true, _) => None,
        }
    }
    async fn make_again_for_undo(
        &self,
        _: &Thread,
        _: MissingWorktree,
        _: Option<Arc<FolderLease>>,
        _: UndoAttempt,
    ) -> Result<Option<Box<dyn ReplacedFolder>>, Cause> {
        if !self.worktree.join(".git").exists() {
            // A server killed after this finds a worktree, and the mark would say
            // that the files are back in it.
            assert!(!self.git(&["for-each-ref"]).contains("-done-"));
            let _ = std::fs::remove_dir_all(&self.worktree);
            self.git(&["worktree", "prune"]);
            self.git(&["worktree", "add", "-q", "../repo", "of-thread"]);
        }
        Ok(None)
    }
}

/// An undo in a worktree that ended after the files were back and before that was
/// recorded, as with the server. Also gives `a.txt` as it is then.
async fn stopped_after_the_files(missing: MissingWorktree) -> (Accepted, String) {
    let mut case = Accepted::new("restores-files");
    let to_worktree = "mv repo project
        git -C project branch of-thread
        git -C project worktree add -q ../repo of-thread
        echo hand > repo/a.txt; echo late > repo/late.txt";
    case.place.sh("", to_worktree);
    let project = Arc::new(Project {
        root: case.place.root.join("project"),
        worktree: case.place.repo(),
        git: case.place.environment(),
        missing,
    });
    case.rollback.projects = Want::ready(project.clone() as _);
    case.rollback.worktrees = Want::ready(project as _);
    let stop = case.cancel.clone();
    *case.commands.meanwhile.lock().unwrap() = Some(Box::new(move |_| stop.cancel()));
    case.run(true).await.unwrap_err();
    assert!(case.written().is_empty());
    case.cancel = CancellationToken::new();
    let then = case.a_txt();
    // Neither the person's nor the branch's.
    assert!(!["hand\n", "one\n"].contains(&then.as_str()), "{then}");
    assert!(!case.has_late_txt());
    (case, then)
}

/// The mark that the files are back is in the repository, and outlives the
/// worktree that they are gone with.
#[tokio::test]
async fn a_worktree_made_again_after_a_stop_gets_its_files_again() {
    let ways = [
        (MissingWorktree::Gone, "rm -r repo"),
        (MissingWorktree::Leftover, "rm repo/.git"),
        (MissingWorktree::OfTask { is_own_gone: true }, "rm -r repo"),
    ];
    for (missing, remove) in ways {
        let (case, then) = stopped_after_the_files(missing).await;
        case.place.sh("", remove);
        case.run(false).await.unwrap();
        assert_eq!(case.a_txt(), then, "{missing:?}");
        assert!(!case.written().is_empty());
    }
}

/// What the person did there since stays.
#[tokio::test]
async fn a_worktree_that_was_there_all_along_is_not_put_back_twice() {
    for missing in [
        MissingWorktree::Gone,
        MissingWorktree::OfTask { is_own_gone: true },
    ] {
        let (case, _) = stopped_after_the_files(missing).await;
        case.place
            .sh("repo", "echo since > a.txt; echo new > late.txt");
        case.run(false).await.unwrap();
        assert_eq!(case.a_txt(), "since\n", "{missing:?}");
        assert!(case.has_late_txt());
        assert!(!case.written().is_empty());
    }
}

/// Nothing is replaced in the folder of a task, so who else uses it matters only
/// before the files are put back.
#[tokio::test]
async fn the_checkouts_of_a_task_are_there_before_others_are_looked_for() {
    let (case, notes) = missing(MissingWorktree::OfTask { is_own_gone: true }, true, |_| {});
    case.run(false).await.unwrap();
    assert_eq!(*notes.lock().unwrap(), ["made", "opened"]);

    let (mut case, notes) = missing(MissingWorktree::OfTask { is_own_gone: true }, true, |_| {});
    case.rollback.imported = Want::ready(Arc::new(All) as _);
    case.run(false).await.unwrap_err();
    assert_eq!(*notes.lock().unwrap(), ["made"]);
}

/// The thread shows it after the last turn that is left, or alone.
#[tokio::test]
async fn an_undo_that_works_tells_what_it_kept() {
    let folders = |named: &str| {
        format!(
            "Files that were in the way are kept in {named}. Some may exist nowhere else, so look before you delete them."
        )
    };
    let ways = [
        (0, None),
        (1, Some("/made/up/.replaced-one-1")),
        (
            3,
            Some("/made/up/.replaced-one-1, /made/up/.replaced-one-2 and /made/up/.replaced-one-3"),
        ),
        (
            5,
            Some(
                "/made/up/.replaced-one-1, /made/up/.replaced-one-2, /made/up/.replaced-one-3 and 2 more",
            ),
        ),
    ];
    for (count, named) in ways {
        let (mut case, notes) = missing(MissingWorktree::Leftover, true, |_| {});
        let worktrees = Missing(MissingWorktree::Leftover, notes, count);
        case.rollback.worktrees = Want::ready(Arc::new(worktrees) as _);
        case.run(false).await.unwrap();
        assert_eq!(case.told(), None);
        let items = case.events("turn-item.updated");
        let items = items.iter().map(|event| &event["payload"]);
        let notices = Vec::from_iter(items.filter(|item| item["type"] == "system_notice"));
        let Some(named) = named else {
            assert!(notices.is_empty(), "{notices:?}");
            continue;
        };
        assert_eq!(notices.len(), 1);
        let notice = notices[0];
        assert_eq!(notice["message"], folders(named));
        assert_eq!(notice["title"], "Files kept");
        assert_eq!(notice["id"], "turn-item:undo-kept:command:rollback");
        // Last, and in a run that is still there.
        let last = case
            .written()
            .last()
            .map(stored::to_value)
            .unwrap()
            .unwrap();
        assert_eq!(&last["payload"], notice);
        let gone = case.events("run.updated");
        assert!(!gone.is_empty());
        assert!(
            gone.iter()
                .all(|run| run["payload"]["id"] != notice["runId"])
        );
    }
}

/// What is left of a folder is removed only once the files are back.
#[tokio::test]
async fn a_folder_set_aside_for_an_undo_is_given_back_if_it_fails() {
    let (case, notes) = missing(MissingWorktree::Leftover, true, |_| {});
    case.run(false).await.unwrap();
    let all = ["made", "opened", "merged", "discarded", "dropped"];
    assert_eq!(*notes.lock().unwrap(), all);

    // What an undo before a kill of the server left is finished with too.
    let (case, notes) = missing(MissingWorktree::SetAside, true, |_| {});
    case.run(false).await.unwrap();
    assert_eq!(*notes.lock().unwrap(), all);

    let (case, notes) = missing(MissingWorktree::Leftover, false, |_| {});
    case.run(false).await.unwrap_err();
    assert_eq!(*notes.lock().unwrap(), ["made", "opened", "dropped"]);
    // Nothing deletes what is kept, so the person has to know of it.
    let expected = format!(
        "{FAILED} Files that were in the way are kept in /made/up/.replaced-one-1. Some may exist nowhere else, so look before you delete them."
    );
    assert_eq!(case.told().unwrap(), expected);

    let (case, notes) = missing(MissingWorktree::Leftover, true, |_| {});
    std::fs::write(case.place.repo().join(".git/index.lock"), "").unwrap();
    case.run(false).await.unwrap_err();
    assert_eq!(
        *notes.lock().unwrap(),
        ["made", "opened", "merged", "dropped"]
    );
}

#[tokio::test]
async fn no_folder_moves_when_the_undo_cannot_go_on() {
    // Another agent has the name of the instance by now.
    let (case, notes) = missing(MissingWorktree::Leftover, true, |_| {});
    case.threads.change(|records| {
        for thread in &mut records.provider_threads {
            thread.native_thread_ref = None;
            thread.driver = parse(&json!("other"));
        }
    });
    case.run(false).await.unwrap_err();
    assert!(notes.lock().unwrap().is_empty());

    let (mut case, notes) = missing(MissingWorktree::Leftover, true, |_| {});
    case.rollback.imported = Want::ready(Arc::new(All) as _);
    case.run(false).await.unwrap_err();
    assert!(notes.lock().unwrap().is_empty());
}

/// The server was killed when the files were back and nothing was recorded yet.
#[tokio::test]
async fn an_undo_repeated_after_a_kill_ends_with_the_folder_set_aside() {
    for (is, is_kept) in [
        (MissingWorktree::SetAside, true),
        // The worktree that had the files is gone, and this one never had them.
        (MissingWorktree::Leftover, false),
        (MissingWorktree::Gone, false),
    ] {
        let (case, notes) = missing(is, true, |_| {});
        let main = case.threads.main();
        let EffectRequest::ThreadRollback { checkpoint_id, .. } = &case.effect.request else {
            panic!("not a rollback")
        };
        let checkpoint = main.checkpoints.iter().find(|it| it.id == *checkpoint_id);
        let checkpoint = checkpoint.unwrap();
        let mut scopes = main.checkpoint_scopes.iter();
        let scope = scopes.find(|it| it.id == checkpoint.scope_id).unwrap();
        let request = case.effect.command_id.as_str();
        let checkpoints = case.place.checkpoints(&case.env, None);
        let restored = checkpoints.restore(request, scope, checkpoint, &[]);
        restored.await.unwrap();
        let undone = case.a_txt();
        case.place.sh("repo", "echo since > a.txt");

        case.run(false).await.unwrap();
        let expected = if is_kept { "since\n" } else { &undone };
        assert_eq!(case.a_txt(), expected, "{is:?}");
        assert!(!case.written().is_empty());
        let notes = notes.lock().unwrap();
        let ends = is != MissingWorktree::Gone;
        assert_eq!(notes.contains(&"merged"), ends);
        assert_eq!(notes.contains(&"discarded"), ends, "{notes:?}");
        // Only the mark.
        let others = "! git for-each-ref | grep pre-rewind | grep -v -- -done-";
        case.place.sh("repo", others);
    }
}

/// The rest of a server around the feature.
struct Rest(Accepted);

impl Feature for Rest {
    fn name(&self) -> &'static str {
        "rest"
    }
    fn register(&self, app: &mut Registry) {
        let case = &self.0;
        app.provides(Arc::new(ServerOptions {
            host: None,
            port: 0,
            base_dir: case.place.root.join("state"),
            state_dir: case.place.root.join("state/userdata"),
            cwd: case.place.repo(),
            static_dir: None,
            no_browser: true,
            auto_bootstrap_project_from_cwd: false,
        }));
        app.provides::<Env>(Arc::new(case.env.clone()));
        app.provides::<dyn Reads>(Arc::new(case.threads.clone()));
        app.provides::<dyn EventSink>(Arc::new(case.sink.clone()));
        app.provides::<dyn Dispatcher>(case.commands.clone());
        app.provides(case.rollback.adapters.get().unwrap().clone());
        app.provides(case.rollback.sessions.get().unwrap().clone());
        app.provides(case.rollback.policy.get().unwrap().clone());
        app.provides(case.rollback.projects.get().unwrap().clone());
        app.provides(case.rollback.shells.get().unwrap().clone());
        *case.effects.lock().unwrap() = Some(app.needs());
    }
}

/// The server stops in the middle of an undo, and starts again after somebody has
/// worked in the folder.
#[tokio::test]
async fn an_undo_in_a_server_that_stops_is_finished_and_not_done_twice() {
    let case = Accepted::new("restores-files");
    let (reached, go) = (case.place.root.join("reached"), case.place.root.join("go"));
    let slow = format!(
        "mkfifo ../go; echo 'a.txt filter=slow' > .git/info/attributes
         git config filter.slow.smudge 'if [ -p {go} ]; then echo > {reached}; read -r _ < {go}; rm {go}; fi; cat'",
        go = go.display(),
        reached = reached.display()
    );
    case.place.sh("repo", &slow);
    let rest = Rest(case);
    let app = assemble(&[&CheckpointsFeature, &rest]).unwrap();
    let case = rest.0;
    let effects = case.effects.lock().unwrap().take().unwrap();
    let undo = effects.get().get("provider-thread.rollback").unwrap();
    tokio::select! {
        biased;
        done = undo.execute(&case.effect, true, case.cancel.clone()) => panic!("{done:?}"),
        () = until(|| reached.exists()) => {}
    }
    let mut stopping: Vec<_> = app.stop.iter().map(|(_, stop)| stop()).collect();
    let stopping = async {
        for stop in &mut stopping {
            stop.await.unwrap();
        }
    };
    let mut stopping = std::pin::pin!(stopping);
    for _ in 0..100 {
        tokio::select! {
            biased;
            () = &mut stopping => panic!("it does not wait"),
            () = tokio::task::yield_now() => {}
        }
    }
    assert!(case.has_late_txt());
    tokio::fs::write(&go, "\n").await.unwrap();
    stopping.await;
    assert_ne!(case.a_txt(), "hand\n");
    assert!(!case.has_late_txt());
    assert!(case.written().is_empty());

    case.place.sh("repo", "echo since > a.txt");
    case.run(true).await.unwrap();
    assert_eq!(case.a_txt(), "since\n");
    assert!(!case.written().is_empty());
    // Only the mark.
    let others = "! git for-each-ref | grep pre-rewind | grep -v -- -done-";
    case.place.sh("repo", others);
}

/// Before: that the provider could not do it, and to look into the logs.
#[tokio::test]
async fn an_undo_says_which_submodule_or_file_stopped_it() {
    let mut case = Accepted::new("restores-files");
    let refs: Vec<_> = { case.threads.main().checkpoints.into_iter() }
        .map(|checkpoint| checkpoint.r#ref.to_string())
        .collect();
    let submodule = format!(
        "git init -q ../lib; git -C ../lib commit -q --allow-empty -m lib
         git -c protocol.file.allow=always submodule --quiet add ../lib sub 2>/dev/null
         for name in {}; do
           git update-ref $name $(git commit-tree -m sub $(git write-tree))
           git -C sub update-ref $name HEAD
         done
         git commit -qm sub",
        refs.join(" ")
    );
    case.place.sh("repo", &submodule);
    let answers = [
        (
            "case \"$* \" in *\"/repo/sub clean \"*) echo 'no room.' >&2; exit 1;; esac",
            "The rollback failed in the submodule sub: no room. The files are only partly",
        ),
        (
            "case \" $* \" in *\" add \"*) echo 'cannot read x' >&2; exit 1;; esac",
            "The files were not rolled back, because git cannot save them as they are now: cannot read x. Nothing in the folder has changed.",
        ),
    ];
    for (script, expected) in answers {
        let git = git_that(&case.place, script);
        let checkpoints = case.place.checkpoints(&case.env, Some(git));
        case.checkpoints = Arc::new(checkpoints.into());
        case.run(false).await.unwrap_err();
        let told = case.told().unwrap();
        assert!(told.starts_with(expected), "{told}");
        case.commands.sent.lock().unwrap().clear();
    }
}

/// The other server's threads are not among the users of the folder.
#[tokio::test]
async fn files_stay_where_the_server_imported_from_can_work() {
    let mut case = Accepted::new("restores-files");
    case.rollback.imported = Want::ready(Arc::new(All) as _);
    case.run(false).await.unwrap_err();
    assert!(case.agent.opened.lock().unwrap().is_empty());
    case.is_untouched();

    let mut case = Accepted::new("keeps-files");
    case.rollback.imported = Want::ready(Arc::new(All) as _);
    case.run(false).await.unwrap();
    assert!(!case.written().is_empty());
    assert_eq!(case.a_txt(), "hand\n");
    assert!(case.has_late_txt());
}

#[tokio::test]
async fn a_thread_deleted_meanwhile_gets_no_events() {
    let case = Accepted::new("keeps-files");
    let now = case.env.now();
    let delete = move |threads: &super::world::Threads| {
        threads.change(|records| records.thread.deleted_at = Some(now));
    };
    *case.commands.meanwhile.lock().unwrap() = Some(Box::new(delete));
    case.run(false).await.unwrap();
    assert_eq!(case.agent.calls().len(), 1);
    assert_eq!(case.told(), None);
    case.is_untouched();
}

#[tokio::test]
async fn a_thread_that_changed_its_agent_meanwhile_is_left_alone() {
    let case = Accepted::new("keeps-files");
    let switch = |threads: &super::world::Threads| {
        let other = Some(id("provider-thread:other"));
        threads.change(|records| records.thread.active_provider_thread_id = other);
    };
    *case.commands.meanwhile.lock().unwrap() = Some(Box::new(switch));
    case.run(false).await.unwrap_err();
    assert_eq!(case.told().unwrap(), FAILED);
    case.is_untouched();
}

#[tokio::test]
async fn a_checkpoint_captured_meanwhile_is_discarded_too() {
    let case = Accepted::new("keeps-files");
    let last = case.threads.main().checkpoints.pop().unwrap();
    case.threads.change(|records| {
        records.checkpoints.pop();
    });
    let captured = last.clone();
    let capture = |threads: &super::world::Threads| {
        threads.change(|records| records.checkpoints.push(captured));
    };
    *case.commands.meanwhile.lock().unwrap() = Some(Box::new(capture));
    case.run(false).await.unwrap();
    let stale = case.events("checkpoint.captured");
    let stale: Vec<_> = stale.iter().map(|event| &event["payload"]["id"]).collect();
    assert_eq!(stale.len(), 2);
    assert!(stale.contains(&&json!(last.id)));
    assert_eq!(case.refs(), [0, 1]);
}

/// Claude begins a new conversation when nothing of the old one is kept.
#[tokio::test]
async fn a_new_conversation_keeps_the_record_that_runs_point_at() {
    let new = json!({ "driver": "claudeAgent", "nativeId": "native:new", "strength": "strong" });
    let answered = new.clone();
    let case = Accepted::with(
        "to-the-start",
        |agent| {
            let old = &agent.thread;
            let after = ProviderThread {
                id: id("provider-thread:new"),
                native_thread_ref: Some(parse(&answered)),
                ..old.clone()
            };
            let (session, _events, _receive) = FakeSession::new(agent.record.clone(), after);
            agent.session = Arc::new(session);
        },
        None,
    );
    let old = case.agent.thread.clone();
    case.run(false).await.unwrap();
    let written = case.events("provider-thread.updated");
    assert_eq!(written.len(), 1);
    assert_eq!(written[0]["payload"]["id"], json!(old.id));
    assert_eq!(written[0]["payload"]["nativeThreadRef"], new);
    let opened = case.agent.opened.lock().unwrap();
    assert_eq!(
        opened[0].initial_native_thread_id.as_deref(),
        Some("native:claudeAgent:thread:t")
    );
    assert!(opened[0].resume_from.is_some());
}

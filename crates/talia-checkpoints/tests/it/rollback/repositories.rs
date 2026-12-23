//! A rewind with files in a task folder: a thread in its worktree, and the
//! worktree of a second repository beside it.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use talia_app::Want;
use talia_checkpoints::SharedCheckpoints;
use talia_contracts::OrchestrationV2CheckpointStatus as Status;
use talia_git::{begun_ref, pre_rewind_ref, rewound_ref};
use talia_kernel::testing::id;
use talia_kernel::{
    BaselineInput, Cause, CheckpointScopes, EffectRequest, FolderLease, FolderUser,
    MissingWorktree, ReplacedFolder, ThreadRepositories, ThreadRepository, ThreadTaskFolder,
    UndoAttempt, WorktreeRestore,
};
use talia_model::*;
use tokio_util::sync::CancellationToken;

use super::execute::Accepted;
use super::files::FAILED;
use crate::restore::git_that;

struct OneBeside {
    path: String,
    is_there: AtomicBool,
    project_is_worktree: bool,
}

#[async_trait]
impl ThreadRepositories for OneBeside {
    async fn of_thread(
        &self,
        _: &ProjectId,
        _: Option<&str>,
    ) -> Result<Vec<ThreadRepository>, Cause> {
        let api = ThreadRepository {
            name: "api".to_owned(),
            path: self.path.clone(),
            repository_path: "/project/api".to_owned(),
        };
        let is_there = self.is_there.load(Ordering::Relaxed);
        Ok(is_there.then_some(api).into_iter().collect())
    }

    async fn task_folder(&self, worktree_path: &str) -> Result<Option<ThreadTaskFolder>, Cause> {
        assert!(worktree_path.ends_with("/repo"));
        Ok(Some(ThreadTaskFolder {
            project_is_worktree: self.project_is_worktree,
            worktrees: vec![self.path.clone()],
        }))
    }
}

struct TaskFolder {
    case: Accepted,
    api: CheckpointScopeId,
    beside: Arc<OneBeside>,
}

impl TaskFolder {
    /// A thread of three runs that goes back to the first, and a repository
    /// `api` with checkpoints of `runs`: its `a.txt` holds the ordinal. Then
    /// both got changes by hand.
    fn new(runs: &[u64], project_is_worktree: bool) -> Self {
        let mut case = Accepted::new("restores-files");
        let path = case.place.root.join("api");
        std::fs::create_dir(&path).unwrap();
        let path = path.to_str().unwrap().to_owned();
        case.place.sh(
            "api",
            "git init -q . && echo one > a.txt && git add -A && git commit -qm base",
        );
        let main = case.threads.main();
        let root = &main.checkpoint_scopes[0];
        let api = derive::checkpoint_scope(&root.thread_id, "repository:/project/api");
        let scope = CheckpointScope {
            id: api.clone(),
            parent_scope_id: Some(root.id.clone()),
            cwd: path.parse().unwrap(),
            kind: talia_contracts::OrchestrationV2CheckpointScopeKind::Manual,
            label: Some("api".parse().unwrap()),
            repository_path: Some("/project/api".parse().unwrap()),
            ..root.clone()
        };
        let checkpoints = runs.iter().map(|run| {
            let name = talia_git::checkpoint_ref(api.as_str(), *run);
            case.place.sh(
                "api",
                &format!(
                    "echo {run} > a.txt; git add -A
                     git update-ref {name} $(git commit-tree -m {run} $(git write-tree))"
                ),
            );
            let of_root = main.checkpoints.iter();
            let mut of_root = of_root.filter(|it| it.ordinal_within_scope == *run);
            Checkpoint {
                id: derive::checkpoint(&api, &run.to_string()),
                scope_id: api.clone(),
                r#ref: name.parse().unwrap(),
                app_run_ordinal: None,
                ..of_root.next().unwrap().clone()
            }
        });
        let checkpoints: Vec<_> = checkpoints.collect();
        case.place.sh(
            "api",
            "git reset -q --mixed; echo hand > a.txt; echo late > late.txt",
        );
        case.threads.change(|records| {
            records.checkpoint_scopes.push(scope);
            records.checkpoints.extend(checkpoints);
        });
        let beside = Arc::new(OneBeside {
            path,
            is_there: AtomicBool::new(true),
            project_is_worktree,
        });
        let repositories: Arc<dyn ThreadRepositories> = beside.clone();
        case.rollback.repositories = Want::ready(repositories);
        let mut task = Self { case, api, beside };
        task.use_git(None);
        task
    }

    fn use_git(&mut self, git: Option<PathBuf>) {
        let repositories: Arc<dyn ThreadRepositories> = self.beside.clone();
        let checkpoints = self.case.place.checkpoints(&self.case.env, git);
        let checkpoints = checkpoints.with_repositories(Some(repositories));
        self.case.checkpoints = Arc::new(SharedCheckpoints::from(checkpoints));
    }

    /// The first checkpoint of the thread's folder, and that of the repository.
    fn first_refs(&self) -> [String; 2] {
        let main = self.case.threads.main();
        let of = |scope: &CheckpointScopeId| {
            let mut own = main.checkpoints.iter().filter(|it| it.scope_id == *scope);
            own.next().unwrap().r#ref.to_string()
        };
        [of(&main.checkpoint_scopes[0].id), of(&self.api)]
    }

    /// `a.txt` of the repository, and whether what was made by hand is there.
    fn api_files(&self) -> (String, bool) {
        let api = self.case.place.root.join("api");
        let a_txt = std::fs::read_to_string(api.join("a.txt")).unwrap();
        (a_txt, api.join("late.txt").exists())
    }

    /// The names of the refs in the repository, by their ends.
    fn api_refs(&self) -> Vec<String> {
        let place = &self.case.place;
        place.sh(
            "api",
            "git for-each-ref --format='%(refname)' refs/t3 > ../refs",
        );
        let refs = std::fs::read_to_string(place.root.join("refs")).unwrap();
        let refs = refs.lines();
        refs.map(|name| name.rsplit('/').next().unwrap().to_owned())
            // The mark that it went back.
            .filter(|name| !name.contains("-done-"))
            .collect()
    }

    /// The statuses that the rewind gave to the repository's checkpoints.
    fn discarded(&self) -> Vec<u64> {
        let events = self.case.written().into_iter();
        let events = events.filter_map(|event| match event.draft.body {
            EventBody::CheckpointCaptured(it) if it.scope_id == self.api => Some(it),
            _ => None,
        });
        events
            .inspect(|it| assert_eq!(it.status, Status::Stale))
            .map(|it| it.ordinal_within_scope)
            .collect()
    }

    fn unrestored(&self) -> Vec<String> {
        let events = self.case.written();
        let told = events.iter().filter_map(|event| match &event.draft.body {
            EventBody::ThreadMetadataUpdated(thread) => thread.rollback_unrestored.clone(),
            _ => None,
        });
        let told = told.flatten().inspect(|it| {
            assert_eq!(it.request_id.as_str(), "command:rollback");
        });
        told.flat_map(|it| it.repositories)
            .map(|name| name.to_string())
            .collect()
    }

    /// Neither folder changed, and nothing was recorded.
    fn is_untouched(&self) {
        assert!(self.case.written().is_empty());
        assert_eq!(self.case.a_txt(), "hand\n");
        assert!(self.case.has_late_txt());
        assert_eq!(self.api_files(), ("hand\n".to_owned(), true));
    }
}

#[tokio::test]
async fn a_repository_that_a_discarded_run_changed_goes_back_too() {
    let task = TaskFolder::new(&[1, 2, 3], true);
    task.case.run(false).await.unwrap();
    assert_eq!(task.case.a_txt(), "1\n");
    assert!(!task.case.has_late_txt());
    assert_eq!(task.api_files(), ("1\n".to_owned(), false));
    assert!(task.unrestored().is_empty());
    // Later turns get refs of the same names, which must not be found.
    assert_eq!(task.api_refs(), ["1"]);
    assert_eq!(task.discarded(), [2, 3]);
}

/// Checks `api` out again when it is gone.
struct OfTask(PathBuf);

#[async_trait]
impl WorktreeRestore for OfTask {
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
        Some(MissingWorktree::OfTask { is_own_gone: false })
    }
    async fn make_again_for_undo(
        &self,
        _: &Thread,
        _: MissingWorktree,
        _: Option<Arc<FolderLease>>,
        _: UndoAttempt,
    ) -> Result<Option<Box<dyn ReplacedFolder>>, Cause> {
        let script = "[ -e api ] || { git -C api-source worktree prune
            git -C api-source worktree add -q ../api of-thread; }";
        let mut sh = std::process::Command::new("sh");
        let made = sh.args(["-c", script]).current_dir(&self.0).status();
        assert!(made.unwrap().success());
        Ok(None)
    }
}

/// The server stopped after the files were back and before that was recorded, and
/// then somebody removed one checkout and worked in the other.
#[tokio::test]
async fn only_a_repository_that_is_made_anew_gets_its_files_a_second_time() {
    for is_removed in [true, false] {
        let mut task = TaskFolder::new(&[1, 2], true);
        let root = task.case.place.root.clone();
        let to_worktree = "mv api api-source
            git -C api-source branch of-thread
            git -C api-source worktree add -q ../api of-thread
            echo hand > api/a.txt; echo late > api/late.txt";
        task.case.place.sh("", to_worktree);
        let source = root.join("api-source").to_str().unwrap().to_owned();
        task.case.threads.change(|records| {
            let mut scopes = records.checkpoint_scopes.iter_mut();
            let api = scopes.find(|it| it.repository_path.is_some()).unwrap();
            api.repository_path = Some(source.parse().unwrap());
        });
        task.case.rollback.worktrees = Want::ready(Arc::new(OfTask(root.clone())) as _);
        let stop = task.case.cancel.clone();
        *task.case.commands.meanwhile.lock().unwrap() = Some(Box::new(move |_| stop.cancel()));
        task.case.run(true).await.unwrap_err();
        assert!(task.case.written().is_empty());
        assert_eq!(task.api_files(), ("1\n".to_owned(), false));
        task.case.cancel = CancellationToken::new();

        task.case.place.sh("repo", "echo since > a.txt");
        let then = if is_removed {
            "rm -r api"
        } else {
            "echo since > api/a.txt"
        };
        task.case.place.sh("", then);
        task.case.run(false).await.unwrap();
        assert_eq!(task.case.a_txt(), "since\n");
        let expected = if is_removed { "1\n" } else { "since\n" };
        assert_eq!(task.api_files(), (expected.to_owned(), false));
        assert!(task.unrestored().is_empty());
        let marks = "test $(git for-each-ref | grep -c pre-rewind) = 1
            git for-each-ref | grep -q -- -done-";
        task.case.place.sh("api", marks);
    }
}

#[tokio::test]
async fn a_repository_that_cannot_go_back_leaves_all_as_they_were() {
    let task = TaskFolder::new(&[1, 2], true);
    task.case.place.sh("api", "touch .git/index.lock");
    task.case.run(false).await.unwrap_err();
    let told =
        "Git's index is locked in api. Wait for other Git operations to finish, then try again.";
    assert_eq!(task.case.told().unwrap(), told);
    task.case.place.sh("api", "rm .git/index.lock");
    task.is_untouched();
    assert_eq!(task.api_refs(), ["1", "2"]);

    // Its name is in the message.
    let ignored = "rm a.txt; mkdir a.txt; echo mine > a.txt/key; echo key > .gitignore";
    task.case.commands.sent.lock().unwrap().clear();
    task.case.place.sh("api", ignored);
    task.case.run(false).await.unwrap_err();
    let told = task.case.told().unwrap();
    let start = "The files were not rolled back, because git cannot save them as they are now in api: a.txt/key is in the way";
    assert!(told.starts_with(start), "{told}");
    assert_eq!(task.case.a_txt(), "hand\n");
    task.case.place.sh("api", "test $(cat a.txt/key) = mine");
}

#[tokio::test]
async fn a_repository_that_no_discarded_run_changed_is_not_named() {
    let task = TaskFolder::new(&[1], true);
    task.case.run(false).await.unwrap();
    assert_eq!(task.case.a_txt(), "1\n");
    assert_eq!(task.api_files(), ("hand\n".to_owned(), true));
    assert!(task.unrestored().is_empty());
}

#[tokio::test]
async fn a_repository_nobody_knows_the_past_of_stays_and_is_named_first() {
    let task = TaskFolder::new(&[3], true);
    task.case.run(false).await.unwrap();
    assert_eq!(task.case.a_txt(), "1\n");
    assert_eq!(task.api_files(), ("hand\n".to_owned(), true));
    assert_eq!(task.unrestored(), ["api"]);
    let events = task.case.written();
    assert!(matches!(
        events[0].draft.body,
        EventBody::ThreadMetadataUpdated(_)
    ));
}

#[tokio::test]
async fn in_a_linked_project_folder_the_repositories_go_back() {
    let missing = |records: &mut ThreadRecords| {
        let root = records.checkpoint_scopes[0].id.clone();
        let own = { records.checkpoints.iter_mut() }.filter(|it| it.scope_id == root);
        own.for_each(|it| it.status = Status::Missing);
    };
    let task = TaskFolder::new(&[1, 2], false);
    task.case.threads.change(missing);
    task.case.run(false).await.unwrap();
    assert_eq!(task.api_files(), ("1\n".to_owned(), false));
    assert!(task.unrestored().is_empty());
    assert_eq!(task.case.a_txt(), "hand\n");
    assert!(task.case.has_late_txt());

    // A project that is a repository should have had a snapshot.
    let task = TaskFolder::new(&[1, 2], true);
    task.case.threads.change(missing);
    task.case.run(false).await.unwrap_err();
    assert!(task.case.agent.opened.lock().unwrap().is_empty());
    task.is_untouched();

    let task = TaskFolder::new(&[], false);
    task.case.threads.change(missing);
    task.case.run(false).await.unwrap_err();
    assert!(task.case.agent.opened.lock().unwrap().is_empty());
    task.is_untouched();
}

#[tokio::test]
async fn a_thread_in_one_of_the_repositories_stops_it_before_the_agent_goes_back() {
    let mut task = TaskFolder::new(&[1, 2], true);
    let folder = task.case.place.root.join("api/inner");
    task.case.threads.users.as_mut().unwrap().push(FolderUser {
        thread_id: id("thread:new"),
        project_id: id("project:p"),
        worktree_path: Some(folder.to_str().unwrap().to_owned()),
        parent_thread_id: None,
        is_subagent: false,
        other_folders: Vec::new(),
    });
    task.case.run(false).await.unwrap_err();
    assert!(task.case.agent.opened.lock().unwrap().is_empty());
    task.is_untouched();
}

#[tokio::test]
async fn keeping_the_files_keeps_those_of_the_repositories() {
    let mut task = TaskFolder::new(&[1, 2], true);
    let EffectRequest::ThreadRollback { restore_files, .. } = &mut task.case.effect.request else {
        unreachable!()
    };
    *restore_files = Some(false);
    task.case.run(false).await.unwrap();
    assert_eq!(task.api_files(), ("hand\n".to_owned(), true));
    assert_eq!(task.case.a_txt(), "hand\n");
    assert!(task.unrestored().is_empty());
}

/// The run after an undo has the number of the discarded one, during which the
/// repository was checked out.
#[tokio::test]
async fn a_repository_that_came_in_a_discarded_run_has_a_baseline_in_the_next() {
    let task = TaskFolder::new(&[3], true);
    let checkpoints = task.case.checkpoints.get();
    let scope = task.case.threads.main().checkpoint_scopes[0].clone();
    let start = || {
        checkpoints.capture_baseline(BaselineInput {
            scope: scope.clone(),
            ordinal_within_scope: 1,
            source_ordinal_within_scope: None,
            project_id: id("project:p"),
            worktree_path: None,
        })
    };
    task.beside.is_there.store(false, Ordering::Relaxed);
    start().await.unwrap();
    task.beside.is_there.store(true, Ordering::Relaxed);
    start().await.unwrap();
    assert_eq!(task.api_refs(), ["3"]);
    task.case.run(false).await.unwrap();
    start().await.unwrap();
    assert_eq!(task.api_refs(), ["1"]);
}

/// Then the others go back all the same.
#[tokio::test]
async fn a_repository_whose_checkpoint_is_gone_stays_and_is_named() {
    let task = TaskFolder::new(&[1, 2], true);
    let [_, api] = task.first_refs();
    task.case
        .place
        .sh("api", &format!("git update-ref -d {api}"));
    task.case.run(false).await.unwrap();
    assert_eq!(task.case.a_txt(), "1\n");
    assert_eq!(task.api_files(), ("hand\n".to_owned(), true));
    assert_eq!(task.unrestored(), ["api"]);
}

/// The project's folder can be in its own task folder under another name.
#[tokio::test]
async fn a_folder_with_two_names_goes_back_once() {
    let task = TaskFolder::new(&[1, 2], true);
    let [own, api] = task.first_refs();
    let link = format!("rm -r api; ln -s repo api; git -C repo update-ref {api} {own}");
    task.case.place.sh(".", &link);
    task.case.run(false).await.unwrap();
    assert_eq!(task.case.a_txt(), "1\n");
    assert!(!task.case.has_late_txt());
    assert!(task.unrestored().is_empty());
}

fn as_it_is(name: &str) -> String {
    format!(
        "git add -A; git update-ref {name} $(git commit-tree -m now $(git write-tree)); git reset -q"
    )
}

/// The next undo discards all of that, so all is named, and at once.
#[tokio::test]
async fn an_undo_that_does_not_go_on_names_what_changed_in_each_folder() {
    let again = "It did not go on, so that this is not lost. Roll back again to discard it too.";
    let told = |task: &TaskFolder| {
        let told = task.case.told().unwrap();
        told.split(" An earlier attempt").next().unwrap().to_owned()
    };
    let task = TaskFolder::new(&[1, 2], true);
    let [own, api] = task
        .first_refs()
        .map(|name| begun_ref(&name, "command:rollback"));
    task.case.place.sh("repo", &as_it_is(&own));
    let error = task.case.run(true).await.unwrap_err();
    assert!(!error.retry);
    let expected = "The rollback was interrupted before it had looked at api, so what changed there since is not known.";
    assert_eq!(told(&task), format!("{expected} {again}"));
    task.is_untouched();

    task.case.commands.sent.lock().unwrap().clear();
    task.case.place.sh("api", &as_it_is(&api));
    task.case.place.sh("api", "echo since > b.txt");
    task.case.place.sh("repo", "echo since > c.txt");
    task.case.run(true).await.unwrap_err();
    let expected = "The rollback was interrupted, and since then c.txt and b.txt in api changed.";
    assert_eq!(told(&task), format!("{expected} {again}"));
    task.is_untouched();
}

/// Another try would discard it.
#[tokio::test]
async fn what_somebody_changed_during_the_undo_is_named_and_it_is_not_tried_again() {
    let mut task = TaskFolder::new(&[1, 2], true);
    let root = task.case.place.root.clone();
    let git = |task: &TaskFolder, at: &str, then: &str| {
        let root = root.display();
        let script = format!(
            "case \"$* \" in {at}) if [ -e {root}/once ]; then rm {root}/once; echo late > {root}/repo/b.txt; {then}; fi;; esac"
        );
        task.case.place.sh(".", "touch once");
        Some(git_that(&task.case.place, &script))
    };
    task.use_git(git(&task, "*\"/api \"*\" write-tree \"*", ":"));
    let error = task.case.run(true).await.unwrap_err();
    assert!(!error.retry);
    let told = "While the rollback was under way, b.txt changed. It did not go on, so that this is not lost. The files are as they were before it.";
    assert_eq!(task.case.told().unwrap(), told);
    task.is_untouched();

    task.case.commands.sent.lock().unwrap().clear();
    task.case.place.sh("repo", "rm b.txt");
    task.use_git(git(&task, "*\"/api clean \"*", "exit 1"));
    let error = task.case.run(true).await.unwrap_err();
    assert!(!error.retry);
    let before = pre_rewind_ref(&task.first_refs()[0]);
    let told = format!(
        "The rollback failed. The files are only partly as they were before it. Meanwhile b.txt changed, and that was left. Git keeps them as they were under {before}, there and in each submodule. Get them from there before you roll back again: a rollback that works deletes it."
    );
    assert_eq!(task.case.told().unwrap(), told);
    task.is_untouched();
    task.case.place.sh("repo", "test $(cat b.txt) = late");
}

/// The thread's own folder has no repository, so what an earlier attempt did is
/// only in the others.
#[tokio::test]
async fn in_a_linked_project_folder_an_earlier_attempt_is_found_in_the_repositories() {
    let mut task = TaskFolder::new(&[1, 2], false);
    task.case.place.sh("repo", "rm -rf .git");
    task.case.threads.change(|records| {
        let root = records.checkpoint_scopes[0].id.clone();
        let own = { records.checkpoints.iter_mut() }.filter(|it| it.scope_id == root);
        own.for_each(|it| it.status = Status::Missing);
    });
    let [_, api] = task.first_refs();
    let before = pre_rewind_ref(&api);
    let leave = |mark: &str| format!("git update-ref {before} HEAD; git update-ref {mark} HEAD");
    task.case
        .place
        .sh("api", &leave(&begun_ref(&api, "command:older")));
    let sessions = std::mem::replace(&mut task.case.rollback.sessions, Want::absent());
    task.case.run(false).await.unwrap_err();
    let told = task.case.told().unwrap();
    let expected = format!(
        "{FAILED} An earlier attempt was interrupted, so the files can be only partly put back. Git keeps them as they were before it under {before} in api, there and in each submodule."
    );
    assert_eq!(told, expected);

    // It was not interrupted: only what it left was not dropped any more.
    task.case.commands.sent.lock().unwrap().clear();
    let done = rewound_ref(&api, "command:older");
    task.case
        .place
        .sh("api", &format!("git update-ref {done} HEAD"));
    task.case.run(false).await.unwrap_err();
    assert_eq!(task.case.told().unwrap(), FAILED);

    task.case.rollback.sessions = sessions;
    task.case.run(false).await.unwrap();
    assert_eq!(task.api_files(), ("1\n".to_owned(), false));
    // As when the server stops before the effect ends.
    task.case.threads.change(|records| {
        for run in records.runs.iter_mut().filter(|run| run.ordinal > 1) {
            run.status = RunStatus::RolledBack;
        }
        for checkpoint in &mut records.checkpoints {
            if checkpoint.ordinal_within_scope > 1 {
                checkpoint.status = Status::Stale;
            }
        }
    });
    task.case.place.sh("api", "echo since > a.txt");
    task.case.run(false).await.unwrap();
    assert_eq!(task.api_files().0, "since\n");
    assert_eq!(task.case.agent.opened.lock().unwrap().len(), 1);
}

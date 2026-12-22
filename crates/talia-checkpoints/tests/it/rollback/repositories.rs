//! A rewind with files in a task folder: a thread in its worktree, and the
//! worktree of a second repository beside it.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use talia_app::Want;
use talia_checkpoints::SharedCheckpoints;
use talia_contracts::OrchestrationV2CheckpointStatus as Status;
use talia_git::GIT_INDEX_LOCKED_DETAIL;
use talia_kernel::testing::id;
use talia_kernel::{
    BaselineInput, Cause, CheckpointScopes, EffectRequest, FolderLease, FolderUser,
    MissingWorktree, ReplacedFolder, ThreadRepositories, ThreadRepository, ThreadTaskFolder,
    WorktreeRestore,
};
use talia_model::*;
use tokio_util::sync::CancellationToken;

use super::execute::Accepted;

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
        let checkpoints = case.place.checkpoints(&case.env, None);
        let checkpoints = checkpoints.with_repositories(Some(repositories.clone()));
        case.checkpoints = Arc::new(SharedCheckpoints::from(checkpoints));
        case.rollback.repositories = Want::ready(repositories);
        Self { case, api, beside }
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
    assert_eq!(task.case.told().unwrap(), GIT_INDEX_LOCKED_DETAIL);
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

//! A rewind with files in a task folder: a thread in its worktree, and the
//! worktree of a second repository beside it.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use talia_app::Want;
use talia_checkpoints::SharedCheckpoints;
use talia_contracts::OrchestrationV2CheckpointStatus as Status;
use talia_kernel::testing::id;
use talia_kernel::{
    BaselineInput, Cause, CheckpointScopes, EffectRequest, FolderUser, ThreadRepositories,
    ThreadRepository, ThreadTaskFolder,
};
use talia_model::*;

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
async fn a_repository_that_a_discarded_run_changed_stays_and_is_named() {
    let task = TaskFolder::new(&[1, 2, 3], true);
    task.case.run(false).await.unwrap();
    assert_eq!(task.case.a_txt(), "1\n");
    assert!(!task.case.has_late_txt());
    assert_eq!(task.api_files(), ("hand\n".to_owned(), true));
    assert_eq!(task.unrestored(), ["api"]);
    // Later turns get refs of the same names, which must not be found.
    assert_eq!(task.api_refs(), ["1"]);
    assert_eq!(task.discarded(), [2, 3]);

    // What is left there is no change of the next turn.
    let scope = task.case.threads.main().checkpoint_scopes[0].clone();
    let baseline = BaselineInput {
        scope,
        ordinal_within_scope: 1,
        source_ordinal_within_scope: None,
        project_id: id("project:p"),
        worktree_path: None,
    };
    let checkpoints = task.case.checkpoints.get();
    checkpoints.capture_baseline(baseline).await.unwrap();
    let name = talia_git::checkpoint_ref(task.api.as_str(), 1);
    let is_start = format!(
        "ref=$(git rev-parse -q --verify {name}-start || git rev-parse {name})
         test $(git show $ref:a.txt) = hand; git cat-file -e $ref:late.txt"
    );
    task.case.place.sh("api", &is_start);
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
async fn in_a_linked_project_folder_only_the_conversation_goes_back() {
    let missing = |records: &mut ThreadRecords| {
        let root = records.checkpoint_scopes[0].id.clone();
        let own = { records.checkpoints.iter_mut() }.filter(|it| it.scope_id == root);
        own.for_each(|it| it.status = Status::Missing);
    };
    let task = TaskFolder::new(&[1, 2], false);
    task.case.threads.change(missing);
    task.case.run(false).await.unwrap();
    assert_eq!(task.api_files(), ("hand\n".to_owned(), true));
    assert_eq!(task.unrestored(), ["api"]);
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

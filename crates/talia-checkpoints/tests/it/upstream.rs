//! The cases of `tests/upstream/cases.mjs`: the refs, the files and the events
//! are those of upstream's own services (`tests/upstream/record.sh`).

use std::path::Path;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use talia_app::RpcError;
use talia_checkpoints::{Checkpoints, Folders, RollbackError};
use talia_contracts::stored;
use talia_kernel::testing::id;
use talia_kernel::{
    BaselineInput, Cause, CheckpointScopes, CommandCommit, RootScopeInput, ThreadRepositories,
    ThreadRepository, ThreadTaskFolder, cause,
};
use talia_model::{Checkpoint, CheckpointScope, ProjectId};

use crate::support::{Place, Server, Stored, UNDO, env, records};

/// A commit as the recorder writes it: without the ids of its events.
fn committed(commit: &CommandCommit) -> Value {
    let events = commit.events.iter().map(|event| {
        let mut event = stored::to_value(event).unwrap();
        event.as_object_mut().unwrap().remove("id").unwrap();
        event
    });
    assert!(commit.effects.is_empty() && commit.cancel_effects.is_none());
    json!({
        "commandId": commit.command_id,
        "threadId": commit.thread_id,
        "commandType": commit.command_type,
        "acceptedAt": commit.accepted_at,
        "effects": [],
        "events": events.collect::<Vec<_>>(),
    })
}

async fn replay(name: &str) {
    let expected = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/upstream/expected");
    let expected = std::fs::read_to_string(expected.join(format!("{name}.json"))).unwrap();
    let place = Place::new();
    let names = Names::of(&place, &serde_json::from_str(&expected).unwrap());
    let case = names.put(&expected);
    let case: Value = serde_json::from_str(&case).unwrap();
    let lines = |lines: &Value| {
        let lines = lines.as_array().unwrap().iter();
        let lines: Vec<_> = lines.map(|line| line.as_str().unwrap()).collect();
        lines.join("\n")
    };
    if case["git"] != json!(false) {
        place.sh("repo", "git init -q .");
    }
    place.sh("repo", &lines(&case["setup"]));
    let folder = case["cwd"].as_str().unwrap_or("repo");
    let cwd = place.root.join(folder);
    let (env, clock) = env();
    let reached = Reached::default();
    reached.set(&place, &case["reaches"]);
    let repositories: Arc<dyn ThreadRepositories> = Arc::new(reached.clone());
    let checkpoints = place.checkpoints(&env, None);
    let checkpoints = checkpoints.with_repositories(Some(repositories));
    let mut answers = case["answers"].as_array().unwrap().iter();
    let millis = |time: &Value| {
        let time: talia_model::Timestamp = serde_json::from_value(time.clone()).unwrap();
        time.epoch_millis()
    };

    for (at, step) in case["steps"].as_array().unwrap().iter().enumerate() {
        let what = format!("{name}, step {at}: {step}");
        if step.get("sh").is_some() {
            place.sh(folder, &lines(&step["sh"]));
        } else if let Some(reach) = step.get("reach") {
            if reach.is_null() {
                *reached.0.lock().unwrap() = None;
            } else {
                reached.set(&place, reach);
            }
        } else if let Some(gone) = step["remove"].as_str() {
            std::fs::remove_dir_all(place.root.join(gone)).unwrap();
        } else if step.get("start").is_some() {
            let answer = answers.next().unwrap();
            let input = &answer["input"];
            clock.set_millis(millis(&input["scope"]["createdAt"])).await;
            let scope: CheckpointScope = serde_json::from_value(input["scope"].clone()).unwrap();
            let prepared = checkpoints.prepare_root_run_scope(RootScopeInput {
                thread_id: scope.thread_id.clone(),
                run_id: scope.run_id.clone().unwrap(),
                root_node_id: scope.node_id.clone(),
                provider_thread_id: scope.provider_thread_id.clone().unwrap(),
                cwd: scope.cwd.to_string(),
                created_at: scope.created_at,
            });
            assert_eq!(
                stored::to_value(&prepared.await.unwrap()).unwrap(),
                input["scope"],
                "{what}"
            );
            let baseline = checkpoints.capture_baseline(BaselineInput {
                scope,
                ordinal_within_scope: input["ordinalWithinScope"].as_u64().unwrap(),
                source_ordinal_within_scope: input["sourceOrdinalWithinScope"].as_u64(),
                project_id: id("project:p"),
                worktree_path: None,
            });
            let error = baseline.await.err();
            assert_eq!(
                error.is_some(),
                !answer["error"].is_null(),
                "{what}: {error:?}"
            );
            compare_files(&place, &names, &cwd, answer, &what);
        } else if let Some(run) = step["capture"].as_u64() {
            let answer = answers.next().unwrap();
            clock.set_millis(millis(&answer["now"])).await;
            let records = records(&answer["records"]);
            let mut server = Server::new(env.clone(), checkpoints.clone(), records);
            let scope = answer["scopeId"].as_str().unwrap();
            let done = server.capture(&format!("run:{run}"), scope).await;
            match answer["error"].as_array() {
                None => assert!(done.is_ok(), "{what}: {done:?}"),
                Some(chain) => {
                    let cause = done.unwrap_err().cause.unwrap();
                    assert_eq!(json!(cause.to_string()), *chain.last().unwrap(), "{what}");
                }
            }
            let commits = server.sink.commits();
            assert!(commits.len() <= 1, "{what}");
            let commit = commits.first().map_or(Value::Null, committed);
            assert_eq!(commit, answer["committed"], "{what}");
            compare_files(&place, &names, &cwd, answer, &what);
        } else if step.get("restore").is_some() || step.get("deleteStale").is_some() {
            let answer = answers.next().unwrap();
            let scope: CheckpointScope = serde_json::from_value(answer["scope"].clone()).unwrap();
            let chosen: Vec<Checkpoint> =
                serde_json::from_value(answer["checkpoints"].clone()).unwrap();
            let error = if step.get("restore").is_some() {
                let done = checkpoints.restore(UNDO, &scope, &chosen[0], &[]).await;
                done.err().map(|error| messages(&error))
            } else {
                let done = checkpoints.delete_stale_refs(&scope, &chosen).await;
                // What upstream wraps it in names nothing more.
                done.err().map(|error| {
                    let wrap = "Failed to delete stale checkpoint refs for scope";
                    let wrap = format!("{wrap} {}.", scope.id);
                    [vec![wrap], messages(&error)].concat()
                })
            };
            assert_eq!(json!(error), answer["error"], "{what}");
            compare_files(&place, &names, &cwd, answer, &what);
        } else if let Some(ordinal) = step["undo"].as_u64() {
            let answer = answers.next().unwrap();
            let is_worktree = case["task"]["projectIsWorktree"].as_bool().unwrap();
            let done = undo(&checkpoints, answer, ordinal, is_worktree).await;
            let (error, unrestored) = match done {
                Ok(unrestored) => (Value::Null, unrestored),
                Err(error) => (undo_error(&error), Value::Null),
            };
            assert_eq!(error, answer["error"], "{what}");
            assert_eq!(unrestored, answer["unrestored"], "{what}");
            compare_files(&place, &names, &cwd, answer, &what);
        } else if step.get("diffs").is_some() {
            let answer = answers.next().unwrap();
            let server = Server::new(
                env.clone(),
                checkpoints.clone(),
                records(&answer["records"]),
            );
            for asked in answer["diffs"].as_array().unwrap() {
                let input = &asked["input"];
                let answered = match server.diff(input.clone()).await {
                    Ok(mut success) => {
                        shorten(&mut success["diff"]);
                        if let Some(others) = success.get_mut("repositories") {
                            let others = others.as_array_mut().unwrap();
                            others.iter_mut().for_each(|it| shorten(&mut it["diff"]));
                        }
                        json!({"input": input, "success": success})
                    }
                    Err(RpcError::Fail(failure)) => json!({"input": input, "failure": failure}),
                    Err(other) => panic!("{what}: {other}"),
                };
                assert_eq!(answered, *asked, "{what}");
            }
        }
    }
    assert!(answers.next().is_none());
}

/// The messages from the error down to what is under it.
fn messages(error: &dyn std::error::Error) -> Vec<String> {
    let mut chain = vec![error.to_string()];
    let mut at = error.source();
    while let Some(error) = at {
        chain.push(error.to_string());
        at = error.source();
    }
    chain
}

/// A long patch is recorded by its hash (`short` in the recorder).
fn shorten(diff: &mut Value) {
    let text = diff.as_str().unwrap();
    let units: Vec<u16> = text.encode_utf16().collect();
    if units.len() > 6000 {
        let hash = Sha256::digest(text);
        let hash: String = hash.iter().map(|byte| format!("{byte:02x}")).collect();
        *diff = json!({
            "bytes": text.len(),
            "end": String::from_utf16_lossy(&units[units.len() - 60..]),
            "sha256": hash,
        });
    }
}

/// What the recorder writes for the names that depend on where a repository is.
struct Names(Vec<(String, String)>);

impl Names {
    fn of(place: &Place, case: &Value) -> Self {
        let root = place.root.to_str().unwrap();
        let once = root.replace('/', "%2F");
        let mut names = vec![
            ("$TWICE".to_owned(), once.replace('%', "%25")),
            ("$ONCE".to_owned(), once),
            ("$ROOT".to_owned(), root.to_owned()),
        ];
        let steps = case["steps"].as_array().unwrap().iter();
        let reaches = steps.map(|step| &step["reach"]).chain([&case["reaches"]]);
        let lists = reaches.flat_map(|it| [&it["folders"], &it["submodules"]]);
        for repository in lists.filter_map(Value::as_array).flatten() {
            let source = repository.get("source").unwrap_or(&repository["path"]);
            let source = source.as_str().unwrap();
            let name = format!("repository:{root}/{source}");
            let scope = talia_model::derive::checkpoint_scope(&id("thread:t"), &name);
            let key = talia_git::checkpoint_ref(scope.as_str(), 0);
            let key = key.rsplit('/').nth(2).unwrap().to_owned();
            names.push((format!("$KEY({source})"), key));
        }
        Self(names)
    }

    fn put(&self, text: &str) -> String {
        let put = |text: String, (name, value): &(String, String)| text.replace(name, value);
        self.0.iter().fold(text.to_owned(), put)
    }

    fn take(&self, text: &str) -> String {
        let take = |text: String, (name, value): &(String, String)| text.replace(value, name);
        self.0.iter().fold(text.to_owned(), take)
    }
}

/// A repository without the ids of its checkpoints' commits, which have the ref
/// in their message (`comparable` in the recorder).
fn comparable(text: &str) -> String {
    let text = format!("\n{text}");
    let mut sections = text.split("\n== ");
    let head = sections.next().unwrap();
    let (mut commits, mut others) = (Vec::new(), vec![head.to_owned()]);
    let (mut refs, mut at) = (Vec::new(), 0);
    for section in sections {
        if let Some(lines) = section.strip_prefix("refs\n") {
            refs = lines.split('\n').collect();
            refs.sort_unstable();
            others.push(format!("refs\n{}", refs.join("\n")));
            at = others.len();
        } else if section.starts_with("commit ") {
            commits.push(section.to_owned());
        } else {
            others.push(section.to_owned());
        }
    }
    commits.sort();
    others.splice(at..at, commits);
    let mut all = others.join("\n== ");
    for line in refs.iter().filter(|line| line.starts_with("refs/t3/")) {
        let (name, commit) = line.split_once(' ').unwrap();
        all = all.replace(commit, &format!("<{name}>"));
    }
    all
}

/// The repositories the thread reaches; `None` when they cannot be read.
#[derive(Clone, Default)]
pub struct Reached(Arc<Mutex<Option<Vec<ThreadRepository>>>>);

impl Reached {
    pub fn set(&self, place: &Place, reach: &Value) {
        let at = |path: &Value| {
            let path = place.root.join(path.as_str().unwrap());
            path.to_str().unwrap().to_owned()
        };
        let list = |name: &str| reach[name].as_array().cloned().unwrap_or_default();
        let all = [list("folders"), list("submodules")].concat();
        let all = all.iter().map(|it| ThreadRepository {
            name: it["name"].as_str().unwrap().to_owned(),
            path: at(&it["path"]),
            repository_path: at(it.get("source").unwrap_or(&it["path"])),
        });
        *self.0.lock().unwrap() = Some(all.collect());
    }
}

#[async_trait]
impl ThreadRepositories for Reached {
    async fn of_thread(
        &self,
        _: &ProjectId,
        _: Option<&str>,
    ) -> Result<Vec<ThreadRepository>, Cause> {
        let reached = self.0.lock().unwrap().clone();
        reached.ok_or_else(|| cause("the folders cannot be read"))
    }

    async fn task_folder(&self, _: &str) -> Result<Option<ThreadTaskFolder>, Cause> {
        panic!("only the rollback asks")
    }
}

/// The files of a rewind with files to run `ordinal`; gives what it left.
async fn undo(
    checkpoints: &Checkpoints,
    answer: &Value,
    ordinal: u64,
    project_is_worktree: bool,
) -> Result<Value, RollbackError> {
    let records = records(&answer["records"]);
    let thread = records.thread.clone();
    let root = { records.checkpoint_scopes.iter() }
        .find(|it| it.repository_path.is_none())
        .unwrap()
        .clone();
    let checkpoint = { records.checkpoints.iter() }
        .find(|it| it.scope_id == root.id && it.ordinal_within_scope == ordinal)
        .unwrap()
        .clone();
    let task = ThreadTaskFolder {
        project_is_worktree,
        worktrees: Vec::new(),
    };
    let reads = Stored(Arc::new(Mutex::new(records)));
    let own = (&root, &checkpoint);
    let folders = Folders::choose(checkpoints, &reads, &thread, own, ordinal, Some(&task));
    let folders = folders.await?;
    let unrestored = folders.restore(checkpoints, &id(UNDO)).await?;
    Ok(unrestored.map_or(Value::Null, |it| stored::to_value(&it).unwrap()))
}

fn undo_error(error: &RollbackError) -> Value {
    let (reason, causes) = match error {
        RollbackError::InvalidTarget => ("rollback-target-invalid", Vec::new()),
        RollbackError::Restore(error) => ("unexpected-failure", messages(error)),
        error => ("unexpected-failure", vec![error.to_string()]),
    };
    json!({ "reason": reason, "causes": causes })
}

fn compare_files(place: &Place, names: &Names, cwd: &Path, answer: &Value, what: &str) {
    // Upstream leaves no marks.
    place.drop_marks(cwd);
    for (path, _) in answer["repositories"].as_object().into_iter().flatten() {
        place.drop_marks(Path::new(path));
    }
    let is_locked = ["restore_with_a_locked_index", "undo_that_fails_in_the"];
    let is_locked = is_locked.iter().any(|name| what.starts_with(name));
    // Upstream leaves the snapshot of a folder with a locked index, though nothing
    // was changed.
    let expected = |text: &str| match is_locked {
        true => without_snapshot(text),
        false => text.to_owned(),
    };
    for (path, theirs) in answer["repositories"].as_object().into_iter().flatten() {
        let ours = place.files(Path::new(path));
        let ours = ours.map(|text| comparable(&names.take(&text)));
        let theirs = theirs.as_str().map(|text| names.take(&expected(text)));
        assert_eq!(ours, theirs, "{what}, in {path}");
    }
    let theirs = answer["files"].as_str().map(expected);
    let theirs = theirs.map(|text| text.replace(place.root.to_str().unwrap(), "$ROOT"));
    assert_eq!(place.files(cwd), theirs, "{what}");
}

/// The text of [`Place::files`] without the ref `pre-rewind` and its commit.
fn without_snapshot(text: &str) -> String {
    let parts = text.split("\n== ");
    let parts = parts.filter(|part| {
        let title = part.lines().next().unwrap_or_default();
        !title.contains("/pre-rewind")
    });
    let text = parts.collect::<Vec<_>>().join("\n== ");
    let lines = text.split_inclusive('\n');
    lines
        .filter(|line| !line.contains("/pre-rewind "))
        .collect()
}

macro_rules! cases {
    ($($name:ident),* $(,)?; not yet: $($later:ident),* $(,)?) => {
        $(#[tokio::test] async fn $name() { replay(stringify!($name)).await })*

        #[test]
        fn every_recorded_case_is_replayed() {
            let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/upstream/expected");
            let files = std::fs::read_dir(folder).unwrap();
            let mut recorded: Vec<_> = files
                .map(|file| file.unwrap().file_name().into_string().unwrap())
                .collect();
            recorded.sort();
            let mut replayed = vec![
                $(concat!(stringify!($name), ".json"),)*
                $(concat!(stringify!($later), ".json"),)*
            ];
            replayed.sort();
            assert_eq!(recorded, replayed);
        }
    };
}

cases!(
    copied_baseline,
    diffs_around_a_failed_checkpoint,
    diffs_below_the_repository,
    diffs_by_how_the_run_ended,
    diffs_of_binary_files,
    diffs_of_many_files,
    diffs_of_turns,
    diffs_too_large,
    diffs_with_edits_between_the_turns,
    diffs_with_refs_gone,
    diffs_with_the_folder_gone,
    diffs_without_a_baseline,
    diffs_without_git,
    diffs_without_what_git_brought,
    edited_added_deleted_renamed_ignored,
    edits_between_the_runs,
    empty_repository,
    failed_run,
    folder_below_the_repository,
    folder_is_gone,
    folder_without_git,
    git_init_during_the_run,
    interrupted_run,
    large_and_binary_files,
    locked_ref,
    no_changes,
    no_commits,
    no_such_run,
    repeated,
    repositories_in_a_plain_folder,
    repositories_inside_a_checkout,
    repositories_of_a_side_chat,
    repositories_of_a_task_folder,
    repositories_switched_and_pulled,
    repositories_that_come_and_go,
    repositories_with_large_patches,
    repositories_with_uncommitted_work,
    repositories_without_a_commit_or_gone,
    restore_a_worktree,
    restore_after_a_switch,
    restore_an_earlier_turn,
    restore_below_the_repository,
    restore_the_start,
    restore_what_is_not_there,
    restore_with_a_locked_index,
    rolled_back,
    run_started_again,
    side_chat,
    still_running,
    stop_after_the_end,
    stop_already_answered,
    submodule,
    switched_and_pulled,
    uncommitted_before_the_thread,
    undo_in_a_worktree_with_repositories,
    undo_that_fails_in_the_second_repository,
    undo_to_run_0_in_a_linked_folder,
    undo_to_run_1_in_a_linked_folder,
    undo_with_a_repository_nobody_had_seen,
    undo_with_nothing_to_restore,
    undo_with_repositories_that_cannot_be_read,
    unreadable_repository,
    waiting_run,
    waiting_run_with_stop,
    without_baseline,
    worktree;
    // Upstream takes back a repository that no discarded run changed, and what
    // somebody did there by hand since is lost. talia leaves it: `late.rs`.
    // It refuses every undo when the checkpoint of one repository is gone. talia names
    // that one and takes the others back: `rollback/repositories.rs`.
    not yet:
    undo_to_run_2_in_a_linked_folder,
    undo_when_one_snapshot_is_gone,
);

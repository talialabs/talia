//! A repository that somebody checks out in a thread's folder after it was made.
//! Upstream says nothing of one that a run checked out and left without
//! uncommitted work (`undo_with_a_repository_nobody_had_seen` has the other).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use talia_checkpoints::{Checkpoints, Folders, RollbackError};
use talia_contracts::OrchestrationV2CheckpointStatus as Status;
use talia_kernel::testing::id;
use talia_kernel::{BaselineInput, CheckpointScopes, ThreadTaskFolder};
use talia_model::*;

use crate::races::SCOPE;
use crate::support::{Place, Server, Stored, UNDO, env, records};
use crate::upstream::Reached;

/// A thread in `repo`, with the repository `api` beside it from the start.
struct Late {
    place: Place,
    checkpoints: Checkpoints,
    reached: Reached,
    /// What upstream's projection has when each run is captured; the scopes and
    /// checkpoints of the repositories are those captured here.
    answers: Value,
    scopes: Vec<CheckpointScope>,
    captured: Vec<Checkpoint>,
    /// Then an undo takes the repositories back too.
    in_task_folder: bool,
    undos: AtomicU64,
}

impl Late {
    fn new() -> Self {
        let place = Place::with_commit();
        for name in ["api", "late-source"] {
            std::fs::create_dir(place.root.join(name)).unwrap();
            place.sh(
                name,
                "git init -q . && echo one > file.txt && git add -A && git commit -qm base",
            );
        }
        let case = include_str!("../upstream/expected/repositories_that_come_and_go.json");
        let case = case.replace("$ROOT", place.root.to_str().unwrap());
        let case: Value = serde_json::from_str(&case).unwrap();
        let reached = Reached::default();
        let checkpoints = place.checkpoints(&env().0, None);
        let checkpoints = checkpoints.with_repositories(Some(Arc::new(reached.clone())));
        let late = Self {
            place,
            checkpoints,
            reached,
            answers: case["answers"].clone(),
            scopes: Vec::new(),
            captured: Vec::new(),
            in_task_folder: false,
            undos: AtomicU64::new(0),
        };
        late.reach(&["api"]);
        late
    }

    fn reach(&self, names: &[&str]) {
        let folders = names.iter().map(|name| json!({"name": name, "path": name}));
        let folders = json!({ "folders": folders.collect::<Vec<_>>() });
        self.reached.set(&self.place, &folders);
    }

    fn check_out(&self) {
        self.place.sh(".", "git clone -q late-source late");
        self.reach(&["api", "late"]);
    }

    fn answer(&self, what: &str, run: u64) -> &Value {
        let mut answers = self.answers.as_array().unwrap().iter();
        answers.find(|it| it[what] == json!(run)).unwrap()
    }

    fn records(&self, run: u64) -> ThreadRecords {
        let mut records = records(&self.answer("capture", run)["records"]);
        records
            .checkpoint_scopes
            .retain(|it| it.repository_path.is_none());
        records.checkpoint_scopes.extend(self.scopes.clone());
        records.checkpoints = self.captured.clone();
        records
    }

    async fn start(&self, run: u64) {
        let input = &self.answer("start", run)["input"];
        let input = BaselineInput {
            scope: serde_json::from_value(input["scope"].clone()).unwrap(),
            ordinal_within_scope: run - 1,
            source_ordinal_within_scope: None,
            project_id: id("project:p"),
            worktree_path: None,
        };
        self.checkpoints.capture_baseline(input).await.unwrap();
    }

    async fn end(&mut self, run: u64) {
        let (checkpoints, records) = (self.checkpoints.clone(), self.records(run));
        let mut server = Server::new(env().0, checkpoints, records);
        server.capture(&format!("run:{run}"), SCOPE).await.unwrap();
        for event in server.sink.commits().remove(0).events {
            match event.body.clone() {
                EventBody::CheckpointScopeCreated(scope) => self.scopes.push(*scope),
                EventBody::CheckpointCaptured(it) => {
                    self.captured.retain(|old| old.id != it.id);
                    self.captured.push(*it);
                }
                _ => {}
            }
        }
    }

    async fn turn(&mut self, run: u64, script: &str) {
        self.start(run).await;
        self.place.sh(".", script);
        self.end(run).await;
    }

    /// The patches of the repositories, by name, after `last` runs.
    async fn diffs(&self, from: u64, to: u64, last: u64) -> Vec<(String, String)> {
        let server = Server::new(env().0, self.checkpoints.clone(), self.records(last));
        let input = json!({"threadId": "thread:t", "fromTurnCount": from, "toTurnCount": to});
        let answer = server.diff(input).await.unwrap();
        let text = |value: &Value| value.as_str().unwrap().to_owned();
        let found = answer["repositories"].as_array().into_iter().flatten();
        found
            .map(|it| (text(&it["name"]), text(&it["diff"])))
            .collect()
    }

    /// The same as [`Self::undo`], and the runs are gone. The next one has the number after `last`.
    async fn rewind(&mut self, to: u64, last: u64) -> Vec<String> {
        let left = self.undo(to, last).await.unwrap();
        let records = self.records(last);
        let root = &records.checkpoint_scopes[0];
        let discard = { &self.checkpoints }.discard_repository_snapshots(root, &records.thread, to);
        discard.await;
        for checkpoint in &mut self.captured {
            if checkpoint.ordinal_within_scope > to {
                checkpoint.status = Status::Stale;
            }
        }
        left
    }

    /// The snapshots of a repository, by their ordinals, with its `file.txt`.
    /// Without the marks of undos.
    fn snapshots(&self, name: &str) -> Vec<(String, String)> {
        let list = "for ref in $(git for-each-ref --format='%(refname)' refs/t3); do
            echo \"${ref##*/} $(git show $ref:file.txt | tr '\\n' ' ')\"; done > ../refs";
        self.place.sh(name, list);
        let refs = self.file("refs");
        let refs = refs.lines().map(|line| line.split_once(' ').unwrap());
        let refs = refs.filter(|(name, _)| !name.contains("-done-"));
        refs.map(|(name, file)| (name.to_owned(), file.trim().to_owned()))
            .collect()
    }

    /// What a rewind with files to run `to`, after `last` runs, could not take back.
    async fn undo(&self, to: u64, last: u64) -> Result<Vec<String>, RollbackError> {
        let records = self.records(last);
        let thread = records.thread.clone();
        let root = records.checkpoint_scopes[0].clone();
        let mut own = records.checkpoints.iter();
        let own = own.find(|it| it.scope_id == root.id && it.ordinal_within_scope == to);
        let own = own.unwrap().clone();
        let task = self.in_task_folder.then(|| ThreadTaskFolder {
            project_is_worktree: true,
            worktrees: Vec::new(),
        });
        let reads = Stored(Arc::new(Mutex::new(records)));
        let own = (&root, &own);
        let folders = Folders::choose(&self.checkpoints, &reads, &thread, own, to, task.as_ref());
        let folders = folders.await?;
        // Each is a request of its own.
        let request = id(&format!(
            "{UNDO}:{}",
            self.undos.fetch_add(1, Ordering::Relaxed)
        ));
        let left = folders.restore(&self.checkpoints, &request).await?;
        let left = left.into_iter().flat_map(|it| it.repositories);
        Ok(left.map(|name| name.to_string()).collect())
    }

    fn file(&self, name: &str) -> String {
        std::fs::read_to_string(self.place.root.join(name)).unwrap()
    }
}

#[tokio::test]
async fn one_from_between_two_turns_is_captured_shown_and_named() {
    let mut thread = Late::new();
    thread.turn(1, "echo 1 >> api/file.txt").await;
    thread.check_out();
    thread.turn(2, "echo 2 >> api/file.txt").await;
    let work = "echo 3 >> late/file.txt; echo new > late/new.txt; echo 3 >> repo/a.txt";
    thread.turn(3, work).await;

    let diffs = thread.diffs(2, 3, 3).await;
    assert_eq!(diffs.len(), 1);
    assert_eq!(diffs[0].0, "late");
    assert!(diffs[0].1.contains("+3") && diffs[0].1.contains("new.txt"));

    // Not `api`, which turn 2 changed, when only turn 3 goes.
    assert_eq!(thread.undo(2, 3).await.unwrap(), ["late"]);
    assert_eq!(thread.undo(1, 3).await.unwrap(), ["api", "late"]);
    assert_eq!(thread.file("late/file.txt"), "one\n3\n");
    assert!(thread.place.root.join("late/new.txt").exists());
    assert_eq!(thread.file("api/file.txt"), "one\n1\n2\n");
    assert_eq!(thread.file("repo/a.txt"), "one\n");
}

#[tokio::test]
async fn one_from_the_middle_of_a_turn_is_shown_and_named() {
    let commit = "cd late; echo 2 >> file.txt; git commit -qam two";
    let checks_out = [":", "echo 2 >> late/file.txt", commit];
    for work in checks_out {
        let mut thread = Late::new();
        thread.turn(1, "echo 1 >> api/file.txt").await;
        thread.start(2).await;
        thread.check_out();
        thread.place.sh(".", work);
        thread.end(2).await;
        thread.turn(3, "echo 3 >> late/file.txt").await;

        let diffs = thread.diffs(2, 3, 3).await;
        assert_eq!(diffs.len(), 1, "{work}");
        assert!(diffs[0].1.contains("\n+3\n") && !diffs[0].1.contains("\n+2\n"));

        assert_eq!(thread.undo(2, 3).await.unwrap(), ["late"], "{work}");
        thread.place.sh(".", "echo mine >> late/file.txt");
        let now = thread.file("late/file.txt");
        assert_eq!(thread.undo(1, 3).await.unwrap(), ["late"], "{work}");
        assert_eq!(thread.file("late/file.txt"), now, "{work}");
    }
}

/// The next run did not make what the discarded ones left there.
#[tokio::test]
async fn the_run_after_an_undo_shows_only_its_own_work() {
    let and_commits = "echo next >> api/next.txt; git -C api add -A; git -C api commit -qm all";
    for work in ["echo next >> api/next.txt", and_commits] {
        let mut thread = Late::new();
        thread.turn(1, "echo 1 >> api/file.txt").await;
        thread.turn(2, "echo 2 >> api/file.txt").await;
        assert_eq!(thread.rewind(1, 2).await, ["api"], "{work}");
        thread.turn(3, work).await;
        let diffs = thread.diffs(2, 3, 3).await;
        assert_eq!(diffs.len(), 1, "{work}");
        assert!(diffs[0].1.contains("+next"), "{work}");
        assert!(!diffs[0].1.contains("file.txt"), "{}", diffs[0].1);
        let of_run = thread.captured.iter().rfind(|it| !it.files.is_empty());
        let paths: Vec<_> = of_run.unwrap().files.iter().map(|it| &it.path).collect();
        assert_eq!(paths, ["next.txt"], "{work}");

        assert_eq!(thread.rewind(1, 3).await, ["api"], "{work}");
        thread.turn(4, "echo 2 >> repo/a.txt").await;
        assert!(thread.diffs(3, 4, 4).await.is_empty(), "{work}");
        assert!(thread.rewind(1, 4).await.is_empty(), "{work}");
    }
}

/// The repository came with somebody's work in it, and a run wrote over that. The
/// undo leaves the repository as it is, so the snapshot is the only copy.
#[tokio::test]
async fn an_undo_keeps_the_snapshot_of_what_was_there_before_the_runs() {
    let mut thread = Late::new();
    thread.turn(1, "echo 1 >> repo/a.txt").await;
    thread.turn(2, "echo 2 >> repo/a.txt").await;
    thread.check_out();
    thread.place.sh(".", "echo mine > late/file.txt");
    thread.turn(3, "echo 3 > late/file.txt").await;
    let of_run = [("2", "mine"), ("3", "3")].map(|(a, b)| (a.to_owned(), b.to_owned()));
    assert_eq!(thread.snapshots("late"), of_run);

    // Without it nothing is undone.
    let lock = "lock=.git/$(git for-each-ref --format='%(refname)' refs/t3 | head -1)
        echo ${lock%/*}/1.lock > ../lock; touch $(cat ../lock)";
    thread.place.sh("late", lock);
    thread.undo(1, 3).await.unwrap_err();
    assert_eq!(thread.file("repo/a.txt").lines().last(), Some("2"));
    assert_eq!(thread.snapshots("late"), of_run);
    thread.place.sh("late", "rm $(cat ../lock)");

    assert_eq!(thread.rewind(1, 3).await, ["late"]);
    assert_eq!(thread.file("late/file.txt"), "3\n");
    let mine = |ordinal: &str| [(ordinal.to_owned(), "mine".to_owned())];
    assert_eq!(thread.snapshots("late"), mine("1"));
    // Another one right after it, and no record names the snapshot.
    assert!(thread.rewind(0, 3).await.is_empty());
    assert_eq!(thread.snapshots("late"), mine("0"));
}

/// How it was before is not known then, and nobody may take it for that.
#[tokio::test]
async fn an_undo_keeps_no_snapshot_with_the_work_of_a_run_in_it() {
    let mut thread = Late::new();
    thread.turn(1, "echo 1 >> repo/a.txt").await;
    thread.start(2).await;
    thread.check_out();
    thread.place.sh(".", "echo 2 > late/file.txt");
    thread.end(2).await;
    thread.turn(3, "echo 3 > late/file.txt").await;
    assert_eq!(thread.rewind(1, 3).await, ["late"]);
    assert!(thread.snapshots("late").is_empty());
}

/// In a task folder the one that came later goes back to how it came, and the one
/// that came during a run cannot.
#[tokio::test]
async fn in_a_task_folder_one_from_later_goes_back_to_how_it_came() {
    let mut thread = Late::new();
    thread.in_task_folder = true;
    thread.turn(1, "echo 1 >> api/file.txt").await;
    thread.turn(2, "echo 2 >> api/file.txt").await;
    thread.check_out();
    thread.place.sh(".", "echo mine > late/file.txt");
    let work = "echo 3 | tee -a api/file.txt > late/file.txt; echo > late/new.txt";
    thread.turn(3, work).await;
    assert!(thread.rewind(1, 3).await.is_empty());
    assert_eq!(thread.file("late/file.txt"), "mine\n");
    assert!(!thread.place.root.join("late/new.txt").exists());
    assert_eq!(thread.file("api/file.txt"), "one\n1\n");

    // Only its own work is that of the next run, and what follows can go back too.
    thread.turn(4, "echo 4 >> late/file.txt").await;
    let diffs = thread.diffs(3, 4, 4).await;
    assert_eq!(diffs.len(), 1);
    assert!(diffs[0].1.contains("+4") && !diffs[0].1.contains("+mine"));
    thread.place.sh("api", "echo hand >> file.txt");
    assert!(thread.rewind(1, 4).await.is_empty());
    assert_eq!(thread.file("late/file.txt"), "mine\n");
    // No discarded run changed it.
    assert_eq!(thread.file("api/file.txt"), "one\n1\nhand\n");
    assert!(thread.rewind(0, 4).await.is_empty());
    assert_eq!(thread.file("api/file.txt"), "one\n");

    let mut thread = Late::new();
    thread.in_task_folder = true;
    thread.turn(1, "echo 1 >> api/file.txt").await;
    thread.start(2).await;
    thread.check_out();
    thread
        .place
        .sh(".", "echo 2 | tee -a api/file.txt >> late/file.txt");
    thread.end(2).await;
    assert_eq!(thread.rewind(1, 2).await, ["late"]);
    assert_eq!(thread.file("late/file.txt"), "one\n2\n");
    assert_eq!(thread.file("api/file.txt"), "one\n1\n");
}

#[tokio::test]
async fn an_undo_drops_the_snapshots_of_every_later_run() {
    let mut thread = Late::new();
    for run in 1..=3 {
        let work = format!("echo {run} >> api/file.txt");
        thread.turn(run, &work).await;
    }
    // What an undo that was stopped left.
    let scope = { thread.scopes.iter() }.find(|it| it.label.as_deref() == Some("api"));
    let name = talia_git::checkpoint_ref(scope.unwrap().id.as_str(), 9);
    let leave = format!("git update-ref {name} HEAD; git update-ref {name}-start HEAD");
    thread.place.sh("api", &leave);
    thread.rewind(2, 3).await;
    thread.rewind(1, 3).await;
    let left = thread.snapshots("api").into_iter().map(|(name, _)| name);
    assert_eq!(left.collect::<Vec<_>>(), ["0", "1"]);
}

#[tokio::test]
async fn two_repositories_of_one_name_are_both_named() {
    let mut thread = Late::new();
    thread.place.sh(".", "git clone -q late-source late");
    let folders = ["api", "late"].map(|path| json!({"name": "lib", "path": path}));
    let folders = json!({ "folders": folders });
    thread.reached.set(&thread.place, &folders);
    thread.turn(1, "echo 1 >> repo/a.txt").await;
    let work = "echo 2 | tee -a api/file.txt >> late/file.txt";
    thread.turn(2, work).await;
    assert_eq!(thread.undo(1, 2).await.unwrap(), ["lib", "lib"]);
}

/// A message to a working agent starts its run again. How the repository is
/// then is not how the run found it.
#[tokio::test]
async fn a_run_that_starts_again_takes_no_baseline_of_what_came_since() {
    let mut thread = Late::new();
    thread.turn(1, "echo 1 >> api/file.txt").await;
    thread.start(2).await;
    thread.check_out();
    thread.place.sh(".", "echo half >> late/file.txt");
    thread.start(2).await;
    thread.place.sh(".", "echo done >> late/file.txt");
    thread.end(2).await;
    assert_eq!(thread.undo(1, 2).await.unwrap(), ["late"]);
    assert_eq!(thread.file("late/file.txt"), "one\nhalf\ndone\n");
}

#[tokio::test]
async fn one_that_was_removed_again_is_named_too() {
    let mut thread = Late::new();
    thread.check_out();
    thread.turn(1, "echo 1 >> api/file.txt").await;
    thread.turn(2, "echo 2 >> late/file.txt").await;
    thread.start(3).await;
    thread.place.sh(".", "rm -r late");
    thread.reach(&["api"]);
    thread.end(3).await;
    assert_eq!(thread.undo(1, 3).await.unwrap(), ["late"]);
    // Run 3 removed it.
    assert_eq!(thread.undo(2, 3).await.unwrap(), ["late"]);
    assert!(thread.diffs(2, 3, 3).await.is_empty());
}

/// A submodule has checkpoints of its own, and those of the folder around it.
#[tokio::test]
async fn a_submodule_goes_back_with_the_folder_or_is_named() {
    for is_known in [true, false] {
        let mut thread = Late::new();
        let add = "cd repo
            git -c protocol.file.allow=always submodule --quiet add ../late-source sub 2>/dev/null
            git commit -qm sub";
        thread.place.sh(".", add);
        let reach = json!({ "submodules": [{ "name": "sub", "path": "repo/sub" }] });
        thread.reached.set(&thread.place, &reach);
        thread.turn(1, "echo 1 >> repo/sub/file.txt").await;
        thread
            .turn(2, "echo 2 | tee -a repo/a.txt >> repo/sub/file.txt")
            .await;
        assert_eq!(thread.diffs(1, 2, 2).await[0].0, "sub");
        if !is_known {
            let of_folder = &thread.records(2).checkpoint_scopes[0].id;
            let name = talia_git::checkpoint_ref(of_folder.as_str(), 1);
            let forget = format!("git -C repo/sub update-ref -d {name}");
            thread.place.sh(".", &forget);
        }
        let left = thread.undo(1, 2).await.unwrap();
        assert_eq!(thread.file("repo/a.txt"), "one\n");
        let file = thread.file("repo/sub/file.txt");
        if is_known {
            assert_eq!(file, "one\n1\n");
            assert!(left.is_empty(), "{left:?}");
        } else {
            assert_eq!(file, "one\n1\n2\n");
            assert_eq!(left, ["sub"]);
        }
    }
}

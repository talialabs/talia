//! Private work arrives noted as private, also on a machine that has no remote
//! of the private repository.

use std::fs;
use std::path::Path;

use super::*;

const PRIVATE: &str = "https://source.tanstack.com/@acme/app.private.git";
const NAME: &str = "acme/app.private";

fn note_in(world: &World, folder: &Path, branch: &str) -> String {
    let key = format!("branch.{branch}.talia-private");
    let listed = world.git(folder, &["config", "--list"]);
    let mut values = listed.lines().filter_map(|line| line.split_once('='));
    let found = values.find(|(name, _)| *name == key);
    found.map(|(_, value)| value.to_owned()).unwrap_or_default()
}

/// The thread's branch is at work; the source says it is private.
fn private_work(how: &[&[&str]]) -> World {
    let world = World::new();
    world.work();
    for args in how {
        world.git(&world.source, args);
    }
    world
}

const NOTED: &[&str] = &["config", "branch.feature/move.talia-private", NAME];
const REMOTE: &[&str] = &["remote", "add", "acme", PRIVATE];

#[tokio::test]
async fn a_private_branch_arrives_noted() {
    let noted: &[&[&str]] = &[NOTED];
    let pushes: &[&[&str]] = &[
        REMOTE,
        &["config", "branch.feature/move.pushRemote", "acme"],
    ];
    let address: &[&[&str]] = &[&["config", "branch.feature/move.pushRemote", PRIVATE]];
    let follows: &[&[&str]] = &[REMOTE, &["config", "branch.feature/move.remote", "acme"]];
    for how in [noted, pushes, address, follows] {
        let world = private_work(how);
        let package = world.pack(Vec::new()).await.unwrap();
        let applied = world.apply(&package).await.unwrap();
        assert!(!applied.unnamed_private);
        let note = note_in(&world, &world.there, "feature/move");
        assert_eq!(note, NAME, "{how:?}");
        // The ref that said so does not stay.
        assert!(!world.refs_there().contains("refs/t3code"));
        let left = world.git(&world.source, &["for-each-ref", "refs/t3code"]);
        assert_eq!(left, "");
    }
}

#[tokio::test]
async fn a_subagents_branch_of_private_work_is_noted() {
    let world = private_work(&[]);
    let child = world.dir.path().join("child");
    let child_name = child.to_str().unwrap();
    let add = ["worktree", "add", "--quiet", "-b", "child", child_name];
    world.git(&world.source, &add);
    let key = "branch.child.talia-private";
    world.git(&world.source, &["config", key, NAME]);
    write(&child, "found.txt", "what the subagent found\n");
    let moved = "t3code/moved/01234567/0-child";
    let extra = Extra {
        cwd: Some(child_name.to_owned()),
        branch: moved.to_owned(),
    };
    let package = world.pack(vec![extra]).await.unwrap();
    world.apply(&package).await.unwrap();
    assert_eq!(note_in(&world, &world.there, moved), NAME);
    assert_eq!(note_in(&world, &world.there, "feature/move"), NAME);
}

#[tokio::test]
async fn an_ordinary_branch_arrives_without_a_setting_and_is_pushed() {
    let world = private_work(&[]);
    let package = world.pack(Vec::new()).await.unwrap();
    let config = world.there.join(".git/config");
    let before = fs::read_to_string(&config).unwrap();
    let applied = world.apply(&package).await.unwrap();
    assert_eq!(fs::read_to_string(&config).unwrap(), before);
    let folder = Path::new(&applied.worktree_path);
    let settings = GitSettings::new(environment(world.dir.path()));
    let driver = GitDriver::new(settings, Arc::new(CountingUuids::default()));
    let pushed = driver.push_current_branch(folder, Some("feature/move"), None);
    pushed.await.unwrap();
    let remote = world.dir.path().join("remote.git");
    let head = world.git(&remote, &["rev-parse", "refs/heads/feature/move"]);
    assert_eq!(head, package.tip);
}

#[tokio::test]
async fn private_work_stays_noted_there_and_back() {
    let world = private_work(&[NOTED]);
    let package = world.pack(Vec::new()).await.unwrap();
    let applied = world.apply(&package).await.unwrap();
    let there = Path::new(&applied.worktree_path);
    write(there, "more.txt", "done over there\n");
    world.commit(there, "Over there");
    // The note was lost here meanwhile; the branch is free to move.
    let unset = ["config", "--unset", "branch.feature/move.talia-private"];
    world.git(&world.source, &unset);
    world.git(&world.source, &["reset", "--quiet", "--hard"]);
    world.git(&world.source, &["clean", "--quiet", "-fdx"]);
    world.git(&world.source, &["switch", "--quiet", "main"]);
    let back = World {
        dir: tempfile::tempdir().unwrap(),
        source: there.to_owned(),
        there: world.source.clone(),
    };
    let package = back.pack(Vec::new()).await.unwrap();
    back.apply(&package).await.unwrap();
    assert_eq!(note_in(&back, &world.source, "feature/move"), NAME);
}

#[tokio::test]
async fn a_name_that_cannot_be_read_still_notes_the_branch() {
    let world = private_work(&[&[
        "config",
        "branch.feature/move.talia-private",
        "not a repository",
    ]]);
    let package = world.pack(Vec::new()).await.unwrap();
    let applied = world.apply(&package).await.unwrap();
    assert!(applied.unnamed_private);
    let note = note_in(&world, &world.there, "feature/move");
    assert_eq!(note, "unknown/unknown.private");
}

#[tokio::test]
async fn a_move_that_fails_leaves_no_note() {
    let world = private_work(&[NOTED]);
    let package = world.pack(Vec::new()).await.unwrap();
    let config = world.there.join(".git/config");
    let before = fs::read_to_string(&config).unwrap();
    write(&world.worktree(), "mine.txt", "not the move's\n");
    world.apply(&package).await.err().unwrap();
    let after = fs::read_to_string(&config).unwrap();
    // Git leaves the section's header when its last setting goes.
    assert!(!after.contains("talia-private"), "{before}\n{after}");
}

/// Only the note says here that the work is private.
#[tokio::test]
async fn private_work_that_arrived_is_not_pushed_without_the_private_remote() {
    let world = private_work(&[NOTED]);
    let package = world.pack(Vec::new()).await.unwrap();
    let applied = world.apply(&package).await.unwrap();
    let folder = Path::new(&applied.worktree_path);
    let settings = GitSettings::new(environment(world.dir.path()));
    let driver = GitDriver::new(settings, Arc::new(CountingUuids::default()));
    let source = "refs/heads/feature/move";
    let looked =
        driver.refuse_private_commits(folder, source, Some("feature/move"), Some("origin"));
    let refused = looked.await.unwrap_err().to_string();
    assert!(refused.contains(NAME), "{refused}");
    let pushed = driver.push_current_branch(folder, Some("feature/move"), None);
    assert!(pushed.await.is_err());
    let remote = world.dir.path().join("remote.git");
    let heads = world.git(&remote, &["for-each-ref", "--format=%(refname)"]);
    assert_eq!(heads, "refs/heads/main");
}

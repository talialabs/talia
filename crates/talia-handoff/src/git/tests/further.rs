//! Further repositories of a project, whose uncommitted work a move of the
//! project's own folder would leave behind.

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

use talia_contracts::ProjectTrackedFolder;

use super::{World, write};
use crate::git::pack::require_clean_project;
use crate::refusal::Refusal;

async fn check(world: &World, stored: Vec<ProjectTrackedFolder>) -> Result<(), Refusal> {
    let root = world.source.to_str().unwrap();
    require_clean_project(&world.repo(), root, stored, root).await
}

/// A repository with a commit, inside the project, which does not see it.
fn further(world: &World, at: &str, options: &[&str]) {
    let mut args = vec!["init", "--quiet"];
    args.extend(options);
    args.push(at);
    world.git(&world.source, &args);
    let folder = world.source.join(at);
    write(&folder, "work.txt", "committed\n");
    world.commit(&folder, "Work");
    let exclude = world.source.join(".git/info/exclude");
    let before = fs::read_to_string(&exclude).unwrap_or_default();
    write(
        Path::new("/"),
        exclude.to_str().unwrap(),
        &format!("{before}/{at}\n"),
    );
}

fn left_behind(name: &str) -> String {
    format!(
        "Tracked repository {name} has uncommitted changes that a move would leave behind. Commit and push them there, then move again."
    )
}

/// It is let go while `at` is clean, and refused by name with a change in it.
async fn is_guarded(world: &World, at: &str, name: &str) {
    check(world, Vec::new()).await.unwrap();
    let work = world.source.join(at).join("work.txt");
    fs::write(&work, "not committed\n").unwrap();
    let refused = check(world, Vec::new()).await.unwrap_err();
    assert_eq!(refused.message, left_behind(name));
    assert_eq!(fs::read_to_string(&work).unwrap(), "not committed\n");
}

#[tokio::test]
async fn right_inside_and_two_levels_down() {
    let world = World::new();
    further(&world, "top", &[]);
    further(&world, "packages/x", &[]);
    is_guarded(&world, "packages/x", "x").await;
    world.commit(&world.source.join("packages/x"), "Done");
    is_guarded(&world, "top", "top").await;
}

#[tokio::test]
async fn named_in_a_workspace_file() {
    let world = World::new();
    further(&world, "a/b/c/deep", &[]);
    let file = r#"{ "folders": [{ "path": "a/b/c/deep", "name": "The deep one" }] }"#;
    write(&world.source, "all.code-workspace", file);
    is_guarded(&world, "a/b/c/deep", "The deep one").await;
}

#[tokio::test]
async fn with_a_git_file_in_place_of_a_folder() {
    let world = World::new();
    let elsewhere = world.dir.path().join("elsewhere");
    let option = format!("--separate-git-dir={}", elsewhere.display());
    further(&world, "packages/apart", &[&option]);
    assert!(world.source.join("packages/apart/.git").is_file());
    is_guarded(&world, "packages/apart", "apart").await;
}

/// A worktree follows its own repository, as upstream has it, until someone
/// adds it to the project.
#[tokio::test]
async fn a_worktree_counts_once_someone_added_it() {
    let world = World::new();
    let tree = world.source.join("trees/one");
    let path = tree.to_str().unwrap();
    world.git(
        &world.source,
        &["worktree", "add", "--quiet", "-b", "one", path],
    );
    write(&tree, "README.md", "not committed\n");
    check(&world, Vec::new()).await.unwrap();
    let stored = serde_json::json!([{ "path": path, "name": "One" }]);
    let stored = serde_json::from_value(stored).unwrap();
    let refused = check(&world, stored).await.unwrap_err();
    assert_eq!(refused.message, left_behind("One"));
}

#[tokio::test]
async fn one_that_the_project_leaves_out_does_not_hold_a_move_up() {
    let world = World::new();
    further(&world, "vendor/skipped", &[]);
    further(&world, "top", &[]);
    let left_out = world.source.join("vendor/skipped");
    fs::write(left_out.join("work.txt"), "not committed\n").unwrap();
    assert!(check(&world, Vec::new()).await.is_err());
    let file = r#"{ "ignoreRepositories": ["vendor"] }"#;
    write(&world.source, "t3.json", file);
    // Found by an earlier version, and stored with the project.
    let stored = serde_json::json!([{ "path": left_out, "name": "skipped", "discovered": true }]);
    let stored = serde_json::from_value(stored).unwrap();
    check(&world, stored).await.unwrap();
    is_guarded(&world, "top", "top").await;
}

#[tokio::test]
async fn beyond_the_most_that_a_project_tracks() {
    let world = World::new();
    for n in 0..130 {
        fs::create_dir_all(world.source.join(format!("many/d{n:03}"))).unwrap();
        world.git(
            &world.source,
            &["init", "--quiet", &format!("many/d{n:03}")],
        );
    }
    further(&world, "many/last", &[]);
    is_guarded(&world, "many/last", "last").await;
}

#[tokio::test]
async fn what_cannot_be_looked_at_is_not_taken_for_empty() {
    let world = World::new();
    let gone = world.source.join("gone");
    let gone = gone.to_str().unwrap();
    let refused = require_clean_project(&world.repo(), gone, Vec::new(), gone).await;
    let said = refused.unwrap_err().message;
    let start = format!("Could not look for repositories in {gone}. A move could leave");
    assert!(said.starts_with(&start), "{said}");

    // Git does not read this one: it says so rather than that it is clean.
    further(&world, "top", &[]);
    fs::write(world.source.join("top/.git/config"), "[broken\n").unwrap();
    let refused = check(&world, Vec::new()).await.unwrap_err();
    assert_eq!(refused.message, unread("top"));
}

fn unread(name: &str) -> String {
    format!(
        "Git could not read the tracked repository {name}, so it is not known whether a move would leave uncommitted changes behind. Run git status there, or leave it out with ignoreRepositories in t3.json, then move again."
    )
}

fn added(path: &Path, name: &str) -> Vec<ProjectTrackedFolder> {
    let stored = serde_json::json!([{ "path": path, "name": name }]);
    serde_json::from_value(stored).unwrap()
}

#[tokio::test]
async fn a_git_file_whose_repository_git_cannot_read() {
    let world = World::new();
    let elsewhere = world.dir.path().join("elsewhere");
    let option = format!("--separate-git-dir={}", elsewhere.display());
    further(&world, "packages/apart", &[&option]);
    let work = world.source.join("packages/apart/work.txt");
    fs::write(&work, "not committed\n").unwrap();
    fs::write(elsewhere.join("config"), "[broken\n").unwrap();
    let refused = check(&world, Vec::new()).await.unwrap_err();
    assert_eq!(refused.message, unread("apart"));
    assert_eq!(fs::read_to_string(&work).unwrap(), "not committed\n");
}

#[tokio::test]
async fn one_that_was_added_behind_a_closed_folder() {
    let world = World::new();
    let closed = world.dir.path().join("closed");
    let folder = closed.join("work");
    fs::create_dir_all(&folder).unwrap();
    world.git(&folder, &["init", "--quiet"]);
    let mode = |mode| fs::set_permissions(&closed, fs::Permissions::from_mode(mode)).unwrap();
    mode(0o000);
    if fs::read_dir(&closed).is_ok() {
        // Nothing is closed to root.
        return mode(0o755);
    }
    let refused = check(&world, added(&folder, "Work")).await;
    mode(0o755);
    assert_eq!(refused.unwrap_err().message, unread("Work"));
    // One that is gone holds nothing.
    let gone = closed.join("gone");
    check(&world, added(&gone, "Gone")).await.unwrap();
}

/// `tools/.git` is bare and the worktrees lie beside it.
#[tokio::test]
async fn a_bare_repository_has_no_work_of_its_own() {
    let world = World::new();
    let tools = world.source.join("tools");
    let git_dir = tools.join(".git");
    let remote = world.dir.path().join("remote.git");
    let paths = [&remote, &git_dir].map(|it| it.to_str().unwrap());
    world.git(
        &world.source,
        &["clone", "--quiet", "--bare", paths[0], paths[1]],
    );
    let tree = tools.join("one");
    let args = [
        "--git-dir",
        paths[1],
        "worktree",
        "add",
        "--quiet",
        "-b",
        "one",
    ];
    world.git(
        &world.source,
        &[&args[..], &[tree.to_str().unwrap()]].concat(),
    );
    check(&world, Vec::new()).await.unwrap();
    check(&world, added(&tree, "One")).await.unwrap();
    write(&tree, "README.md", "not committed\n");
    let refused = check(&world, added(&tree, "One")).await.unwrap_err();
    assert_eq!(refused.message, left_behind("One"));
}

#[tokio::test]
async fn one_whose_status_fails_is_named() {
    let world = World::new();
    further(&world, "top", &[]);
    let top = world.source.join("top");
    let head = world.git(&top, &["rev-parse", "HEAD"]);
    let link = format!("160000,{head},module");
    world.git(&top, &["update-index", "--add", "--cacheinfo", &link]);
    write(&top, "module/.git", "gitdir: /nowhere\n");
    let refused = check(&world, Vec::new()).await.unwrap_err();
    assert_eq!(
        refused.message,
        "git status failed in the tracked repository top. Run it there to see why, then move again."
    );
}

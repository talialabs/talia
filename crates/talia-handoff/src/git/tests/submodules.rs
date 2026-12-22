//! Moves of a checkout with submodules, as upstream's own tests move them
//! (`HandoffGit.test.ts`).

use std::fs;
use std::path::PathBuf;

use talia_git::SubmoduleMode;
use talia_kernel::KeyedLocks;
use tokio_util::sync::CancellationToken;

use super::{HANDOFF, World, write};
use crate::git::Applied;
use crate::git::apply::{ApplyRequest, apply_in};
use crate::git::pack::Package;
use crate::receive::Bundle;
use crate::refusal::Refusal;

impl World {
    /// A repository to be a submodule of others.
    fn library(&self, name: &str) -> (PathBuf, PathBuf) {
        let home = self.dir.path().to_owned();
        let remote = home.join(format!("{name}.git"));
        let seed = home.join(format!("{name}-seed"));
        let bare = remote.to_str().unwrap();
        self.git(&home, &["init", "--quiet", "--bare", "-b", "main", bare]);
        self.git(&home, &["clone", "--quiet", bare, seed.to_str().unwrap()]);
        write(&seed, "lib.txt", &format!("{name} one\n"));
        self.commit(&seed, "Initial commit");
        self.git(&seed, &["push", "--quiet", "origin", "main"]);
        (remote, seed)
    }

    /// Git refuses a submodule in a folder unless the user's own
    /// configuration allows it; a server would be addressed over a network.
    fn allow_folders(&self) {
        let config = "[protocol \"file\"]\n\tallow = always\n";
        write(self.dir.path(), ".gitconfig", config);
    }

    fn add_module(&self, folder: &std::path::Path, url: &std::path::Path, at: &str) {
        let url = url.to_str().unwrap();
        self.git(folder, &["submodule", "add", "--quiet", url, at]);
        let update = ["submodule", "update", "--init", "--recursive", "--quiet"];
        self.git(folder, &update);
    }

    async fn apply_as(
        &self,
        package: &Package,
        submodules: Option<SubmoduleMode>,
        fenced: bool,
    ) -> Result<Applied, Refusal> {
        let sent = Bundle {
            attachment_id: "pending-bundle".to_owned(),
            branch: package.branch.clone(),
            tip: package.tip.clone(),
            snapshot: package.snapshot.clone(),
        };
        let file = self.dir.path().join("sent.bundle");
        fs::write(&file, &package.bytes).unwrap();
        let request = ApplyRequest {
            repo_root: self.there.to_str().unwrap(),
            handoff_id: HANDOFF,
            bundle_path: &file,
            bundle: &sent,
            extras: &[],
            submodules,
            fenced,
            stop: &CancellationToken::new(),
        };
        let folder = self.worktree();
        let locks = KeyedLocks::default();
        apply_in(&self.repo(), &locks, &request, |_| Ok(folder)).await
    }

    /// A thread's branch that moved `module`, with its nested `inner`, to a
    /// pushed commit. Answers the two commits.
    fn moved_pins(&self) -> (String, String) {
        self.allow_folders();
        let (inner, _) = self.library("inner");
        let (outer, seed) = self.library("outer");
        self.add_module(&seed, &inner, "nested");
        self.commit(&seed, "Add the nested one");
        self.git(&seed, &["push", "--quiet", "origin", "main"]);
        let source = &self.source;
        self.add_module(source, &outer, "module");
        // A gitlink no `.gitmodules` names, which both sides already have.
        let tip = self.git(source, &["rev-parse", "HEAD"]);
        let orphan = format!("160000,{tip},old/orphan");
        fs::create_dir_all(source.join("old/orphan")).unwrap();
        self.git(source, &["update-index", "--add", "--cacheinfo", &orphan]);
        self.git(source, &["commit", "--quiet", "-m", "Add the submodule"]);
        self.git(source, &["push", "--quiet", "origin", "main"]);
        self.git(&self.there, &["pull", "--quiet", "origin", "main"]);

        write(&seed, "lib.txt", "outer two\n");
        self.commit(&seed, "A second commit");
        self.git(&seed, &["push", "--quiet", "origin", "main"]);
        self.git(source, &["switch", "--quiet", "-c", "feature/move"]);
        let module = source.join("module");
        self.git(&module, &["pull", "--quiet", "origin", "main"]);
        let outer_at = self.git(&module, &["rev-parse", "HEAD"]);
        let nested = module.join("nested");
        (outer_at, self.git(&nested, &["rev-parse", "HEAD"]))
    }
}

fn refused<T>(result: Result<T, Refusal>) -> String {
    match result {
        Ok(_) => panic!("it was not refused"),
        Err(error) => error.message,
    }
}

#[tokio::test]
async fn submodules_arrive_at_their_commits_and_nested_ones_with_them() {
    let world = World::new();
    let (outer_at, inner_at) = world.moved_pins();
    let package = world.pack(Vec::new()).await.unwrap();
    let config = world.there.join(".git/config");
    let shared = fs::read_to_string(&config).unwrap();

    let applied = world.apply_as(&package, None, false).await.unwrap();
    let folder = PathBuf::from(&applied.worktree_path);
    let head = |at: &str| world.git(&folder.join(at), &["rev-parse", "HEAD"]);
    assert_eq!(head("module"), outer_at);
    assert_eq!(head("module/nested"), inner_at);
    let read = |at: &str| fs::read_to_string(folder.join(at)).unwrap();
    assert_eq!(read("module/lib.txt"), "outer two\n");
    assert_eq!(read("module/nested/lib.txt"), "inner one\n");
    assert_eq!(world.status(&folder), " M module");
    assert_eq!(fs::read_to_string(&config).unwrap(), shared);
}

#[tokio::test]
async fn top_level_leaves_nested_ones_empty_and_the_project_file_decides() {
    let world = World::new();
    world.moved_pins();
    write(
        &world.there,
        "t3.json",
        r#"{"worktreeSubmodules":"top-level"}"#,
    );
    world.commit(&world.there, "Top level only here");
    let package = world.pack(Vec::new()).await.unwrap();

    let applied = world.apply_as(&package, None, false).await.unwrap();
    let folder = PathBuf::from(&applied.worktree_path);
    assert!(folder.join("module/lib.txt").exists());
    assert!(!folder.join("module/nested/lib.txt").exists());
}

#[tokio::test]
async fn a_machine_that_skips_submodules_refuses_to_lose_a_change() {
    let world = World::new();
    world.moved_pins();
    let package = world.pack(Vec::new()).await.unwrap();
    let before = world.refs_there();

    let skipped = world.apply_as(&package, Some(SubmoduleMode::None), false);
    assert_eq!(
        refused(skipped.await),
        "This move changes submodule module, but worktree submodules are set to Skip here. Enable submodules in project settings, then move again."
    );
    assert_eq!(world.refs_there(), before);
    assert!(!world.worktree().exists());
}

#[tokio::test]
async fn a_limited_link_brings_no_new_address() {
    let world = World::new();
    world.allow_folders();
    let (lib, _) = world.library("lib");
    world.git(&world.source, &["switch", "--quiet", "-c", "feature/move"]);
    world.add_module(&world.source, &lib, "first");
    let package = world.pack(Vec::new()).await.unwrap();
    let before = world.refs_there();

    assert_eq!(
        refused(world.apply_as(&package, None, true).await),
        "Submodule first was added or its URL changed, which requires a full-access link."
    );
    assert_eq!(world.refs_there(), before);
    // A full-access link brings it, staged as it was.
    let applied = world.apply_as(&package, None, false).await.unwrap();
    let folder = PathBuf::from(&applied.worktree_path);
    assert!(folder.join("first/lib.txt").exists());
    assert_eq!(world.status(&folder), "A  .gitmodules\nA  first");
}

#[tokio::test]
async fn a_commit_the_address_does_not_have_takes_everything_back() {
    let world = World::new();
    world.moved_pins();
    let package = world.pack(Vec::new()).await.unwrap();
    let before = world.refs_there();
    let gone = world.dir.path().join("outer.git");
    fs::rename(&gone, world.dir.path().join("away.git")).unwrap();

    let message = refused(world.apply_as(&package, None, false).await);
    assert!(
        message.starts_with("Submodule module at commit "),
        "{message}"
    );
    assert!(message.ends_with(
        " could not be checked out here. Push the submodule commits and check repository access on this machine, then move again."
    ));
    assert_eq!(world.refs_there(), before);
    assert!(!world.worktree().exists());
}

#[tokio::test]
async fn work_that_only_this_machine_has_stays_in_the_submodule() {
    let world = World::new();
    world.moved_pins();
    let module = world.source.join("module");

    write(&module, "lib.txt", "not committed\n");
    assert_eq!(
        refused(world.pack(Vec::new()).await),
        "Submodule module has uncommitted changes. Commit and push them in the submodule, then move again."
    );

    world.commit(&module, "Only here");
    let commit = world.git(&module, &["rev-parse", "HEAD"]);
    assert_eq!(
        refused(world.pack(Vec::new()).await),
        format!(
            "Submodule module is at commit {}, which is not on any remote tracking branch. Push the submodule commits (or fetch/unshallow its remote branches), then move again.",
            &commit[..12]
        )
    );

    // Staged at one commit, checked out at another.
    world.git(&world.source, &["add", "module"]);
    world.git(&module, &["checkout", "--quiet", "HEAD~1"]);
    assert_eq!(
        refused(world.pack(Vec::new()).await),
        "Submodule module has a staged commit change that differs from its working tree. Commit it or update the submodule checkout, then move again."
    );
}

#[tokio::test]
async fn a_repository_nobody_declared_stays_home() {
    let world = World::new();
    let embedded = world.source.join("vendor");
    fs::create_dir_all(&embedded).unwrap();
    world.git(&embedded, &["init", "--quiet", "-b", "main"]);
    write(&embedded, "file", "x\n");
    world.commit(&embedded, "Its own");

    assert_eq!(
        refused(world.pack(Vec::new()).await),
        "vendor is an embedded git repository without a .gitmodules entry. Remove it or add it as a submodule, then move again."
    );
}

#[tokio::test]
async fn update_none_here_refuses_to_lose_a_change() {
    let world = World::new();
    world.moved_pins();
    let package = world.pack(Vec::new()).await.unwrap();
    world.git(&world.there, &["config", "submodule.module.update", "none"]);

    assert_eq!(
        refused(world.apply_as(&package, None, false).await),
        "This move changes submodule module, which is configured with update = none. Commit the submodule change or override its update setting, then move again."
    );
}

#[tokio::test]
async fn an_lfs_file_inside_a_submodule_does_not_move() {
    let world = World::new();
    world.allow_folders();
    let (assets, seed) = world.library("assets");
    let pointer = format!(
        "version https://git-lfs.github.com/spec/v1\noid sha256:{}\nsize 3\n",
        "a".repeat(64)
    );
    write(&seed, "picture.png", &pointer);
    world.commit(&seed, "A pointer");
    world.git(&seed, &["push", "--quiet", "origin", "main"]);
    world.add_module(&world.source, &assets, "assets");

    assert_eq!(
        refused(world.pack(Vec::new()).await),
        "Thread moves do not support Git LFS files inside submodules."
    );
}

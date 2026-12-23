//! Moves of a checkout with submodules, as upstream's own tests move them
//! (`HandoffGit.test.ts`).

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::sync::Arc;

use talia_git::{GitDriver, GitSettings, SubmoduleMode};
use talia_kernel::KeyedLocks;
use talia_kernel::testing::CountingUuids;
use tokio_util::sync::CancellationToken;

use super::{HANDOFF, World, environment, stuck_git, write};
use crate::git::Applied;
use crate::git::apply::{ApplyRequest, apply_in};
use crate::git::pack::Package;
use crate::git::run::Repo;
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

/// A move that failed left nothing behind.
async fn refused_without_a_trace(
    world: &World,
    package: &Package,
    submodules: Option<SubmoduleMode>,
    fenced: bool,
) -> String {
    let before = world.refs_there();
    let message = refused(world.apply_as(package, submodules, fenced).await);
    assert_eq!(world.refs_there(), before);
    assert!(!world.worktree().exists());
    message
}

#[tokio::test]
async fn a_submodule_address_cannot_be_a_folder_of_this_machine() {
    let world = World::new();
    world.moved_pins();
    let package = world.pack(Vec::new()).await.unwrap();
    // Only the user's own configuration allowed folders.
    fs::remove_file(world.dir.path().join(".gitconfig")).unwrap();

    let message = refused_without_a_trace(&world, &package, None, false).await;
    assert!(
        message.starts_with("Submodule module at commit "),
        "{message}"
    );
}

/// Two gitlinks whose `.gitmodules` was written by hand.
fn declare(world: &World, modules: [(&str, &str, &std::path::Path); 2]) {
    let source = &world.source;
    let mut written = String::new();
    for (name, path, url) in modules {
        let url = url.to_str().unwrap();
        written += &format!("[submodule \"{name}\"]\n\tpath = {path}\n\turl = {url}\n");
        let commit = world.git(source, &["rev-parse", "HEAD"]);
        let gitlink = format!("160000,{commit},{path}");
        world.git(source, &["update-index", "--add", "--cacheinfo", &gitlink]);
        fs::create_dir_all(source.join(path)).unwrap();
    }
    write(source, ".gitmodules", &written);
    world.git(source, &["add", ".gitmodules"]);
    world.git(source, &["commit", "--quiet", "-m", "Declare two"]);
}

#[tokio::test]
async fn names_whose_git_directories_would_overlap_are_refused_before_any_clone() {
    let world = World::new();
    let nowhere = std::path::Path::new("/nowhere");
    declare(
        &world,
        [("foo", "dir-a", nowhere), ("foo/hooks", "dir-b", nowhere)],
    );
    let package = world.pack(Vec::new()).await.unwrap();

    assert_eq!(
        refused_without_a_trace(&world, &package, None, false).await,
        "Submodules dir-a and dir-b have overlapping Git metadata names (foo and foo/hooks)."
    );
}

#[tokio::test]
async fn sibling_names_and_dotted_paths_are_taken() {
    let world = World::new();
    world.allow_folders();
    let (lib, _) = world.library("lib");
    let url = lib.to_str().unwrap();
    world.git(&world.source, &["switch", "--quiet", "-c", "feature/move"]);
    for (name, path) in [("deps/objects", "..vendor"), ("deps/library", "library")] {
        let args = ["submodule", "add", "--quiet", "--name", name, url, path];
        world.git(&world.source, &args);
    }
    let package = world.pack(Vec::new()).await.unwrap();

    let applied = world.apply_as(&package, None, false).await.unwrap();
    let folder = PathBuf::from(&applied.worktree_path);
    assert!(folder.join("..vendor/lib.txt").exists());
    assert!(folder.join("library/lib.txt").exists());
}

#[tokio::test]
async fn a_relative_address_is_one_of_the_remote_here_and_no_hook_runs() {
    let world = World::new();
    world.allow_folders();
    world.library("rel");
    world.git(&world.source, &["switch", "--quiet", "-c", "feature/move"]);
    let add = ["submodule", "add", "--quiet", "../rel.git", "rel"];
    world.git(&world.source, &add);
    let package = world.pack(Vec::new()).await.unwrap();

    // Hooks of this user: from their hooks folder and from their template.
    let marker = world.dir.path().join("hook-ran");
    let hooks = world.dir.path().join("template/hooks");
    for name in ["post-checkout", "reference-transaction"] {
        let script = format!("#!/bin/sh\ntouch '{}'\n", marker.display());
        write(&hooks, name, &script);
        let executable = fs::Permissions::from_mode(0o755);
        fs::set_permissions(hooks.join(name), executable).unwrap();
    }
    let config = format!(
        "[protocol \"file\"]\n\tallow = always\n[core]\n\thooksPath = {}\n[init]\n\ttemplateDir = {}\n",
        hooks.display(),
        world.dir.path().join("template").display()
    );
    write(world.dir.path(), ".gitconfig", &config);

    let applied = world.apply_as(&package, None, false).await.unwrap();
    let folder = PathBuf::from(&applied.worktree_path);
    assert!(folder.join("rel/lib.txt").exists());
    assert!(!marker.exists(), "a hook ran");
}

#[tokio::test]
async fn a_program_of_the_users_own_configuration_is_not_looked_for_among_sent_files() {
    let world = World::new();
    world.git(&world.source, &["switch", "--quiet", "-c", "feature/move"]);
    let ran = world.dir.path().join("ran");
    let script = format!("#!/bin/sh\ntouch '{}'\nexit 1\n", ran.display());
    write(&world.source, "tool", &script);
    let executable = fs::Permissions::from_mode(0o755);
    fs::set_permissions(world.source.join("tool"), executable).unwrap();
    let remote = std::path::Path::new("git@example.invalid:lib.git");
    declare(&world, [("a", "a", remote), ("b", "b", remote)]);
    let package = world.pack(Vec::new()).await.unwrap();
    let config = "[core]\n\tsshCommand = ./tool\n";
    write(world.dir.path(), ".gitconfig", config);

    let message = refused_without_a_trace(&world, &package, None, false).await;
    assert!(message.starts_with("Submodule a at commit "), "{message}");
    assert!(!ran.exists(), "a sent file ran");
}

#[tokio::test]
async fn a_limited_link_takes_no_nested_one_from_a_commit_it_changed() {
    let world = World::new();
    world.allow_folders();
    let (inner, _) = world.library("inner");
    let (outer, seed) = world.library("outer");
    let source = &world.source;
    world.add_module(source, &outer, "module");
    world.commit(source, "Add the submodule");
    world.git(source, &["push", "--quiet", "origin", "main"]);
    world.git(&world.there, &["pull", "--quiet", "origin", "main"]);

    // The same address under another name must not take that one's override.
    let kept = fs::read_to_string(source.join(".gitmodules")).unwrap();
    let renamed = kept.replace("[submodule \"module\"]", "[submodule \"private\"]");
    write(source, ".gitmodules", &renamed);
    let other = inner.to_str().unwrap();
    world.git(&world.there, &["config", "submodule.private.url", other]);
    let package = world.pack(Vec::new()).await.unwrap();
    let applied = world.apply_as(&package, None, true).await.unwrap();
    let folder = PathBuf::from(&applied.worktree_path);
    let origin = world.git(&folder.join("module"), &["remote", "get-url", "origin"]);
    assert_eq!(origin, outer.to_str().unwrap());
    let remove = ["worktree", "remove", "--force", &applied.worktree_path];
    world.git(&world.there, &remove);
    write(source, ".gitmodules", &kept);

    // The submodule moves on to a commit that brings one of its own.
    world.add_module(&seed, &inner, "nested");
    world.commit(&seed, "Add a nested one");
    world.git(&seed, &["push", "--quiet", "origin", "main"]);
    let module = source.join("module");
    world.git(&module, &["pull", "--quiet", "origin", "main"]);
    let update = ["submodule", "update", "--init", "--recursive", "--quiet"];
    world.git(source, &[&["-C", "module"][..], &update[..]].concat());
    let package = world.pack(Vec::new()).await.unwrap();

    assert_eq!(
        refused(world.apply_as(&package, None, true).await),
        "Submodule module/nested comes from a changed submodule commit, which requires a full-access link."
    );
}

#[tokio::test]
async fn update_none_skips_a_submodule_nested_or_not_and_the_local_configuration_decides() {
    let world = World::new();
    world.allow_folders();
    let (optional, _) = world.library("optional");
    let (nested, _) = world.library("nested");
    let (outer, seed) = world.library("outer");
    world.add_module(&seed, &nested, "nested-opt");
    let none = "submodule.nested-opt.update";
    world.git(&seed, &["config", "-f", ".gitmodules", none, "none"]);
    world.commit(&seed, "Add an opt-in nested one");
    world.git(&seed, &["push", "--quiet", "origin", "main"]);
    let source = &world.source;
    world.add_module(source, &optional, "vendor/opt");
    let none = "submodule.vendor/opt.update";
    world.git(source, &["config", "-f", ".gitmodules", none, "none"]);
    world.add_module(source, &outer, "outer");
    world.commit(source, "Add both");
    world.git(source, &["push", "--quiet", "origin", "main"]);
    world.git(&world.there, &["pull", "--quiet", "origin", "main"]);
    world.git(source, &["switch", "--quiet", "-c", "feature/move"]);
    let deinit = [
        "submodule",
        "deinit",
        "--force",
        "--quiet",
        "--",
        "vendor/opt",
    ];
    world.git(source, &deinit);
    let package = world.pack(Vec::new()).await.unwrap();

    let applied = world.apply_as(&package, None, false).await.unwrap();
    let folder = PathBuf::from(&applied.worktree_path);
    let cloned = |at: &str| folder.join(at).join(".git").exists();
    assert!(!cloned("vendor/opt") && cloned("outer") && !cloned("outer/nested-opt"));
    let remove = ["worktree", "remove", "--force", &applied.worktree_path];
    world.git(&world.there, &remove);

    let included = world.dir.path().join("included.config");
    let included = included.to_str().unwrap();
    let there = &world.there;
    world.git(
        there,
        &["config", "-f", included, "submodule.outer.update", "none"],
    );
    world.git(there, &["config", "include.path", included]);
    world.git(
        there,
        &["config", "submodule.vendor/opt.update", "checkout"],
    );
    let applied = world.apply_as(&package, None, false).await.unwrap();
    let folder = PathBuf::from(&applied.worktree_path);
    let cloned = |at: &str| folder.join(at).join(".git").exists();
    assert!(cloned("vendor/opt") && !cloned("outer"));
}

/// A move whose clone never ends, ended by `end`, which is told when the clone
/// was reached.
async fn stuck_in_a_clone(end: fn(&CancellationToken)) -> (World, String) {
    let world = World::new();
    world.moved_pins();
    let package = world.pack(Vec::new()).await.unwrap();
    let before = world.refs_there();
    let (program, reached) = stuck_git(world.dir.path(), "clone");
    let mut settings = GitSettings::new(environment(world.dir.path()));
    settings.program = program;
    let ids = Arc::new(CountingUuids::default());
    let stuck = Repo::new(GitDriver::new(settings, ids).without_hooks());
    let stop = CancellationToken::new();
    let sent = Bundle {
        attachment_id: "pending-bundle".to_owned(),
        branch: package.branch.clone(),
        tip: package.tip.clone(),
        snapshot: package.snapshot.clone(),
    };
    let file = world.dir.path().join("sent.bundle");
    fs::write(&file, &package.bytes).unwrap();
    let request = ApplyRequest {
        repo_root: world.there.to_str().unwrap(),
        handoff_id: HANDOFF,
        bundle_path: &file,
        bundle: &sent,
        extras: &[],
        submodules: None,
        fenced: false,
        stop: &stop,
    };
    let folder = world.worktree();
    let locks = KeyedLocks::default();
    let ending = stop.clone();
    let ended = async move {
        // Reading a pipe waits for its writer.
        let read = tokio::task::spawn_blocking(move || fs::read(reached).unwrap());
        read.await.unwrap();
        end(&ending);
    };
    let apply = apply_in(&stuck, &locks, &request, |_| Ok(folder));
    let (applied, ()) = tokio::join!(apply, ended);
    let message = refused(applied);
    assert_eq!(world.refs_there(), before);
    assert!(!world.worktree().exists());
    (world, message)
}

#[tokio::test]
async fn a_stop_during_a_clone_takes_everything_back() {
    let (_world, message) = stuck_in_a_clone(CancellationToken::cancel).await;
    assert_eq!(message, "This environment is stopping.");
}

#[tokio::test]
async fn submodules_that_take_too_long_are_given_up_on() {
    // The clock stands, and then jumps past the limit.
    let jump = |_: &CancellationToken| {
        tokio::task::spawn(async {
            tokio::time::pause();
            tokio::time::advance(std::time::Duration::from_secs(121)).await;
            tokio::time::resume();
        });
    };
    let (_world, message) = stuck_in_a_clone(jump).await;
    assert_eq!(
        message,
        "Checking out submodule module took too long. Check network speed or repository access on this machine, then move again."
    );
}

#[tokio::test]
async fn a_file_of_a_submodule_under_a_filter_is_named_from_the_top() {
    let world = World::new();
    world.allow_folders();
    let (library, seed) = world.library("lib");
    write(&seed, ".gitattributes", "*.key filter=git-crypt\n");
    write(&seed, "a.key", "stored\n");
    world.commit(&seed, "A secret");
    world.git(&seed, &["push", "--quiet", "origin", "main"]);
    world.add_module(&world.source, &library, "module");
    let package = world.pack(Vec::new()).await.unwrap();
    // Set up for the whole machine, so in the new clone too.
    for variable in ["filter.git-crypt.clean", "filter.git-crypt.smudge"] {
        let swap = "tr a-z n-za-m";
        world.git(&world.there, &["config", "--global", variable, swap]);
    }
    let applied = world.apply_as(&package, None, false).await.unwrap();
    let [found] = &applied.as_stored[..] else {
        panic!("{:?}", applied.as_stored);
    };
    assert_eq!(found.path, "module/a.key");
    assert!(found.in_submodule);
    let module = PathBuf::from(&applied.worktree_path).join("module");
    assert_eq!(
        fs::read_to_string(module.join("a.key")).unwrap(),
        "stored\n"
    );
    assert_eq!(world.status(&module), "");
    // Git runs the filter on it once its time changed, and finds it changed.
    let file = fs::File::open(module.join("a.key")).unwrap();
    let other = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    file.set_modified(other).unwrap();
    let back = world
        .pack_back(std::path::Path::new(&applied.worktree_path))
        .await;
    assert_eq!(
        back.err().unwrap().message,
        "Submodule module has changes, or only seems to: a.key is still as Git stores it since the last move. Set up its Git filter git-crypt, delete the file and check it out again, commit and push what else changed there, then move again."
    );
}

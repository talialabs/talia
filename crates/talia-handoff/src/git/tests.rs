//! A checkout packed here and applied to a clone, with real Git in a temporary
//! folder.

use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use talia_git::{Env, GitDriver, GitSettings};
use talia_kernel::KeyedLocks;
use talia_kernel::testing::CountingUuids;
use talia_model::Thread;
use tokio_util::sync::CancellationToken;

mod filters;
mod further;
mod private;
mod submodules;

use super::apply::{ApplyRequest, apply_in, folder_below};
use super::pack::{PackRequest, Package, pack_from};
use super::run::Repo;
use super::{Applied, Extra};
use crate::receive::{Bundle, SubagentBranch};
use crate::refusal::Refusal;

const HANDOFF: &str = "0123456789abcdef";

/// A remote, a clone the thread works in, and a clone on the other machine.
struct World {
    dir: tempfile::TempDir,
    source: PathBuf,
    there: PathBuf,
}

fn environment(home: &Path) -> Env {
    let path = std::env::var_os("PATH").unwrap_or_else(|| "/usr/bin:/bin".into());
    let mut env = Env::from([
        (OsString::from("PATH"), path),
        (OsString::from("HOME"), home.into()),
        (
            OsString::from("XDG_CONFIG_HOME"),
            home.join(".config").into(),
        ),
    ]);
    for (name, value) in [
        ("GIT_CONFIG_NOSYSTEM", "1"),
        ("GIT_AUTHOR_NAME", "Test"),
        ("GIT_AUTHOR_EMAIL", "test@localhost"),
        ("GIT_COMMITTER_NAME", "Test"),
        ("GIT_COMMITTER_EMAIL", "test@localhost"),
    ] {
        env.insert(name.into(), value.into());
    }
    env
}

fn write(folder: &Path, name: &str, text: &str) {
    let path = folder.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

impl World {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let [remote, source, there] =
            ["remote.git", "source", "there"].map(|it| dir.path().join(it));
        let world = Self { dir, source, there };
        let home = world.dir.path().to_owned();
        let remote = remote.to_str().unwrap();
        world.git(&home, &["init", "--quiet", "--bare", "-b", "main", remote]);
        world.git(&home, &["clone", "--quiet", remote, "source"]);
        for (name, text) in [
            ("README.md", "one\n"),
            ("old-name.txt", "to be renamed\n"),
            ("gone.txt", "to be deleted\n"),
            (".gitignore", "ignored.log\nforced.log\n"),
        ] {
            write(&world.source, name, text);
        }
        world.commit(&world.source, "Initial commit");
        world.git(&world.source, &["push", "--quiet", "origin", "main"]);
        world.git(&home, &["clone", "--quiet", remote, "there"]);
        world
    }

    fn git(&self, cwd: &Path, args: &[&str]) -> String {
        let done = Command::new("git")
            .args(args)
            .current_dir(cwd)
            .env_clear()
            .envs(environment(self.dir.path()))
            .output()
            .unwrap();
        let error = String::from_utf8_lossy(&done.stderr);
        assert!(done.status.success(), "git {args:?}: {error}");
        String::from_utf8(done.stdout)
            .unwrap()
            .trim_end()
            .to_owned()
    }

    fn commit(&self, folder: &Path, message: &str) {
        self.git(folder, &["add", "-A"]);
        self.git(folder, &["commit", "--quiet", "-m", message]);
    }

    fn repo(&self) -> Repo {
        let settings = GitSettings::new(environment(self.dir.path()));
        let ids = Arc::new(CountingUuids::default());
        Repo::new(GitDriver::new(settings, ids).without_hooks())
    }

    /// A branch with a commit of its own and every kind of change.
    fn work(&self) {
        let source = &self.source;
        self.git(source, &["switch", "--quiet", "-c", "feature/move"]);
        write(source, "kept.txt", "kept\n");
        self.commit(source, "On the branch");
        write(source, "kept.txt", "kept, then staged\n");
        self.git(source, &["add", "kept.txt"]);
        self.git(source, &["mv", "old-name.txt", "new-name.txt"]);
        fs::remove_file(source.join("gone.txt")).unwrap();
        write(source, "README.md", "changed, not staged\n");
        write(source, "sub/untracked.txt", "nobody added this\n");
        write(source, "run.sh", "#!/bin/sh\n");
        let executable = fs::Permissions::from_mode(0o755);
        fs::set_permissions(source.join("run.sh"), executable).unwrap();
        symlink("kept.txt", source.join("shortcut")).unwrap();
        write(source, "ignored.log", "stays behind\n");
        write(source, "forced.log", "added by hand\n");
        self.git(source, &["add", "--force", "forced.log"]);
    }

    fn status(&self, folder: &Path) -> String {
        let args = ["status", "--porcelain", "--untracked-files=all"];
        self.git(folder, &args)
    }

    async fn pack(&self, extras: Vec<Extra>) -> Result<Package, Refusal> {
        let thread = thread();
        let repo = self.repo();
        let tip = self.git(&self.source, &["rev-parse", "HEAD"]);
        let request = PackRequest {
            thread: &thread,
            cwd: self.source.to_str().unwrap(),
            handoff_id: HANDOFF,
            confirming: false,
            extras,
        };
        pack_from(&repo, &self.source, &tip, request).await
    }

    async fn apply(&self, package: &Package) -> Result<Applied, Refusal> {
        let sent = Bundle {
            attachment_id: "pending-bundle".to_owned(),
            branch: package.branch.clone(),
            tip: package.tip.clone(),
            snapshot: package.snapshot.clone(),
        };
        self.apply_sent(&package.bytes, &sent, &moved(package))
            .await
    }

    async fn apply_sent(
        &self,
        bytes: &[u8],
        sent: &Bundle,
        extras: &[SubagentBranch],
    ) -> Result<Applied, Refusal> {
        let file = self.dir.path().join("sent.bundle");
        fs::write(&file, bytes).unwrap();
        let request = ApplyRequest {
            repo_root: self.there.to_str().unwrap(),
            handoff_id: HANDOFF,
            bundle_path: &file,
            bundle: sent,
            extras,
            submodules: None,
            fenced: false,
            stop: &CancellationToken::new(),
        };
        let folder = self.worktree();
        let locks = KeyedLocks::default();
        apply_in(&self.repo(), &locks, &request, |_| Ok(folder)).await
    }

    fn worktree(&self) -> PathBuf {
        self.dir.path().join("worktrees/moved")
    }

    /// Everything a move could leave in the other repository.
    fn refs_there(&self) -> String {
        let format = "--format=%(refname) %(objectname)";
        self.git(&self.there, &["for-each-ref", format])
    }
}

fn moved(package: &Package) -> Vec<SubagentBranch> {
    let carried = package.extras.iter().filter_map(|extra| {
        Some(SubagentBranch {
            branch: extra.branch.clone(),
            commit: extra.commit.clone()?,
        })
    });
    carried.collect()
}

/// Packing reads only the thread's worktree path, for its task folder.
fn thread() -> Thread {
    let thread = serde_json::json!({
        "id": "thread-1", "projectId": "project-1", "title": "Thread",
        "providerInstanceId": "claudeAgent",
        "modelSelection": { "instanceId": "claudeAgent", "model": "m" },
        "runtimeMode": "full-access", "interactionMode": "default",
        "branch": null, "worktreePath": null,
        "createdBy": "user", "creationSource": "web",
        "lineage": { "parentThreadId": null, "relationshipToParent": null, "rootThreadId": "thread-1" },
        "forkedFrom": null, "activeProviderThreadId": null,
        "createdAt": "2026-01-01T00:00:00.000Z", "updatedAt": "2026-01-01T00:00:00.000Z",
        "archivedAt": null, "deletedAt": null,
    });
    serde_json::from_value(thread).unwrap()
}

#[tokio::test]
async fn a_checkout_arrives_as_it_was() {
    let world = World::new();
    world.work();
    let before = world.status(&world.source);
    let package = world.pack(Vec::new()).await.unwrap();
    assert_eq!(package.branch.as_deref(), Some("feature/move"));
    // Packing writes nothing that stays: the same staging, no ref, no index.
    assert_eq!(world.status(&world.source), before);
    assert_eq!(
        world.git(&world.source, &["for-each-ref", "refs/t3code"]),
        ""
    );
    let git_dir = world.source.join(".git");
    let left = fs::read_dir(git_dir).unwrap().filter_map(Result::ok);
    let left = left.filter(|it| it.file_name().to_string_lossy().starts_with("t3-handoff"));
    assert_eq!(left.count(), 0);

    let applied = world.apply(&package).await.unwrap();
    assert_eq!(applied.branch.as_deref(), Some("feature/move"));
    let folder = Path::new(&applied.worktree_path);
    assert_eq!(world.status(folder), before);
    assert_eq!(world.git(folder, &["rev-parse", "HEAD"]), package.tip);
    for name in ["kept.txt", "README.md", "forced.log", "sub/untracked.txt"] {
        let read = |root: &Path| fs::read_to_string(root.join(name)).unwrap();
        assert_eq!(read(folder), read(&world.source), "{name}");
    }
    let mode = fs::metadata(folder.join("run.sh")).unwrap().permissions();
    assert_eq!(mode.mode() & 0o111, 0o111);
    let link = fs::read_link(folder.join("shortcut")).unwrap();
    assert_eq!(link, Path::new("kept.txt"));
    assert!(!folder.join("ignored.log").exists());
    assert!(!world.refs_there().contains("refs/t3code"));
}

#[tokio::test]
async fn a_subagents_checkout_travels_on_a_branch_of_its_own() {
    let world = World::new();
    world.work();
    let child = world.dir.path().join("child");
    let child_name = child.to_str().unwrap();
    let add = [
        "worktree", "add", "--quiet", "-b", "child", child_name, "main",
    ];
    world.git(&world.source, &add);
    write(&child, "found.txt", "what the subagent found\n");
    let extra = |cwd: Option<&str>, branch: &str| Extra {
        cwd: cwd.map(str::to_owned),
        branch: branch.to_owned(),
    };
    let extras = vec![
        extra(Some(child_name), "t3code/moved/01234567/0-child"),
        extra(None, "no-such-branch"),
    ];
    let package = world.pack(extras).await.unwrap();
    assert!(package.extras[0].uncommitted);
    assert_eq!(
        package.extras[1].left.as_deref(),
        Some("The branch no longer exists here.")
    );
    world.apply(&package).await.unwrap();
    let shown = ["show", "t3code/moved/01234567/0-child:found.txt"];
    assert_eq!(world.git(&world.there, &shown), "what the subagent found");
}

#[tokio::test]
async fn a_branch_there_never_loses_commits() {
    let world = World::new();
    world.work();
    let there = &world.there;
    world.git(there, &["switch", "--quiet", "-c", "feature/move"]);
    write(there, "theirs.txt", "made on the other machine\n");
    world.commit(there, "Theirs");
    world.git(there, &["switch", "--quiet", "main"]);
    let before = world.refs_there();
    let package = world.pack(Vec::new()).await.unwrap();
    let refused = world.apply(&package).await.err().unwrap();
    assert_eq!(
        refused.message,
        "feature/move here has commits the handed-off work lacks. Reconcile the branches, then hand off again."
    );
    assert_eq!(world.refs_there(), before);
    assert!(!world.worktree().exists());
}

#[tokio::test]
async fn a_checkout_that_fails_is_taken_back() {
    let world = World::new();
    world.work();
    let package = world.pack(Vec::new()).await.unwrap();
    let before = world.refs_there();
    // Something is where the worktree would go: the branch made first goes again.
    write(&world.worktree(), "mine.txt", "not the move's\n");
    let refused = world.apply(&package).await.err().unwrap();
    assert_eq!(
        refused.message,
        "A checkout already sits where this one would go."
    );
    assert_eq!(world.refs_there(), before);
    let mine = fs::read_to_string(world.worktree().join("mine.txt")).unwrap();
    assert_eq!(mine, "not the move's\n");
}

#[tokio::test]
async fn a_bundle_that_is_not_what_it_says_is_refused() {
    let world = World::new();
    world.work();
    let package = world.pack(Vec::new()).await.unwrap();
    let before = world.refs_there();
    let sent = |branch: &str, tip: &str, snapshot: &str| Bundle {
        attachment_id: "pending-bundle".to_owned(),
        branch: Some(branch.to_owned()),
        tip: tip.to_owned(),
        snapshot: snapshot.to_owned(),
    };
    let base = world.git(&world.there, &["rev-parse", "HEAD"]);
    let (tip, snapshot) = (package.tip.as_str(), package.snapshot.as_str());
    let lies = [
        sent("feature/move", &base, snapshot),
        sent("feature/move", tip, &base),
        sent("feature/move", "--upload-pack=touch", snapshot),
        sent("--force", tip, snapshot),
        sent("HEAD", tip, snapshot),
        sent("a..b", tip, snapshot),
    ];
    for lie in lies {
        let applied = world.apply_sent(&package.bytes, &lie, &[]).await;
        assert!(
            applied.is_err(),
            "{:?} {} {}",
            lie.branch,
            lie.tip,
            lie.snapshot
        );
        assert_eq!(world.refs_there(), before);
        assert!(!world.worktree().exists());
    }
    // A branch for a subagent's work that is not one of the move's.
    let extras = [SubagentBranch {
        branch: "main".to_owned(),
        commit: tip.to_owned(),
    }];
    let honest = sent("feature/move", tip, snapshot);
    let applied = world.apply_sent(&package.bytes, &honest, &extras).await;
    assert!(applied.is_err());
    assert_eq!(world.refs_there(), before);
}

#[tokio::test]
async fn a_checkout_in_conflict_stays_home() {
    let world = World::new();
    let source = &world.source;
    world.git(source, &["switch", "--quiet", "-c", "other"]);
    write(source, "README.md", "theirs\n");
    world.commit(source, "Theirs");
    world.git(source, &["switch", "--quiet", "main"]);
    write(source, "README.md", "ours\n");
    world.commit(source, "Ours");
    let merge = Command::new("git")
        .args(["merge", "other"])
        .current_dir(source)
        .env_clear()
        .envs(environment(world.dir.path()))
        .output()
        .unwrap();
    assert!(!merge.status.success());
    let refused = world.pack(Vec::new()).await.err().unwrap();
    assert_eq!(
        refused.message,
        "Resolve the merge conflicts in README.md, then move again."
    );
}

/// `git`, with a command that never ends in place of its `at`; it says on the
/// pipe `reached` that it got there.
fn stuck_git(dir: &Path, at: &str) -> (PathBuf, PathBuf) {
    let reached = dir.join("reached");
    let made = Command::new("mkfifo").arg(&reached).status().unwrap();
    assert!(made.success());
    let program = dir.join("stuck-git");
    let script = format!(
        "#!/bin/sh\nfor word in \"$@\"; do\n  if [ \"$word\" = {at} ]; then echo > '{}'; exec sleep 100; fi\ndone\nexec git \"$@\"\n",
        reached.display()
    );
    fs::write(&program, script).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    (program, reached)
}

#[tokio::test]
async fn a_stop_in_the_middle_takes_everything_back_and_a_retry_works() {
    let world = World::new();
    world.work();
    let package = world.pack(Vec::new()).await.unwrap();
    let before = world.refs_there();
    let (program, reached) = stuck_git(world.dir.path(), "checkout");
    let mut settings = GitSettings::new(environment(world.dir.path()));
    settings.program = program;
    let ids = Arc::new(CountingUuids::default());
    let stuck = Repo::new(GitDriver::new(settings, ids).without_hooks());
    let stop = CancellationToken::new();
    let stopping = stop.clone();
    // Reading a pipe waits for its writer.
    let there = tokio::task::spawn_blocking(move || {
        fs::read(reached).unwrap();
        stopping.cancel();
    });
    let file = world.dir.path().join("sent.bundle");
    fs::write(&file, &package.bytes).unwrap();
    let sent = Bundle {
        attachment_id: "pending-bundle".to_owned(),
        branch: package.branch.clone(),
        tip: package.tip.clone(),
        snapshot: package.snapshot.clone(),
    };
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
    let refused = apply_in(&stuck, &locks, &request, |_| Ok(folder)).await;
    assert_eq!(
        refused.err().unwrap().message,
        "This environment is stopping."
    );
    there.await.unwrap();
    assert_eq!(world.refs_there(), before);
    assert!(!world.worktree().exists());
    let listed = world.git(&world.there, &["worktree", "list", "--porcelain"]);
    assert_eq!(listed.matches("worktree ").count(), 1);

    let applied = world.apply(&package).await.unwrap();
    assert_eq!(applied.branch.as_deref(), Some("feature/move"));
}

#[tokio::test]
async fn no_filter_or_fsmonitor_here_runs_a_file_that_was_sent() {
    let world = World::new();
    world.git(&world.source, &["switch", "--quiet", "-c", "feature/move"]);
    let ran = world.dir.path().join("ran");
    let script = format!("#!/bin/sh\ntouch '{}'\ncat\n", ran.display());
    write(&world.source, "a/run", &script);
    let executable = fs::Permissions::from_mode(0o755);
    fs::set_permissions(world.source.join("a/run"), executable).unwrap();
    write(
        &world.source,
        ".gitattributes",
        "*.txt filter=x\n*.md filter=y.z\n",
    );
    write(&world.source, "note.txt", "note\n");
    write(&world.source, "README.md", "changed\n");
    let package = world.pack(Vec::new()).await.unwrap();
    for (name, value) in [
        ("filter.x.smudge", "./a/run"),
        ("filter.x.clean", "./a/run"),
        ("filter.x.required", "true"),
        ("filter.y.z.process", "./a/run"),
        ("core.fsmonitor", "a/run"),
    ] {
        world.git(&world.there, &["config", name, value]);
    }
    let applied = world.apply(&package).await.unwrap();
    assert!(!ran.exists(), "a sent file ran");
    let note = Path::new(&applied.worktree_path).join("note.txt");
    assert_eq!(fs::read_to_string(note).unwrap(), "note\n");
}

#[tokio::test]
async fn a_worktree_git_did_not_finish_is_not_moved() {
    let world = World::new();
    let source = &world.source;
    write(source, ".gitattributes", "z.txt filter=slow\n");
    write(source, "z.txt", "last\n");
    world.commit(source, "Filtered");
    // `git worktree add`, killed while it fills the folder.
    let kill = "kill -9 $(ps -o ppid= -p $PPID) $PPID";
    world.git(source, &["config", "filter.slow.smudge", kill]);
    let half = world.dir.path().join("half");
    let added = Command::new("git")
        .args(["worktree", "add", "--quiet", "-b", "half"])
        .arg(&half)
        .current_dir(source)
        .env_clear()
        .envs(environment(world.dir.path()))
        .status()
        .unwrap();
    assert!(!added.success() && half.join(".git").is_file());
    assert!(!half.join("z.txt").exists());

    let tip = world.git(&half, &["rev-parse", "HEAD"]);
    let thread = thread();
    let request = PackRequest {
        thread: &thread,
        cwd: half.to_str().unwrap(),
        handoff_id: HANDOFF,
        confirming: false,
        extras: Vec::new(),
    };
    let refused = pack_from(&world.repo(), &half, &tip, request).await;
    let message = refused.err().expect("it is not refused").message;
    assert!(
        message.starts_with("git did not finish checking out this worktree."),
        "{message}"
    );
}

/// A server killed while git checks an arriving worktree out leaves it there,
/// holding the branch. The move sent again takes another folder; where it has
/// to take this one, the refusal says how to get past it.
#[tokio::test]
async fn what_a_killed_arrival_leaves_is_named_with_the_way_out() {
    let world = World::new();
    world.work();
    let package = world.pack(Vec::new()).await.unwrap();
    let (program, reached) = stuck_git(world.dir.path(), "checkout");
    let mut settings = GitSettings::new(environment(world.dir.path()));
    settings.program = program;
    let ids = Arc::new(CountingUuids::default());
    let stuck = Repo::new(GitDriver::new(settings, ids).without_hooks());
    let file = world.dir.path().join("sent.bundle");
    fs::write(&file, &package.bytes).unwrap();
    let sent = Bundle {
        attachment_id: "pending-bundle".to_owned(),
        branch: package.branch.clone(),
        tip: package.tip.clone(),
        snapshot: package.snapshot.clone(),
    };
    let stop = CancellationToken::new();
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
    let there = tokio::task::spawn_blocking(move || fs::read(reached).unwrap());
    // Dropped there, as by a kill: nothing is taken back.
    tokio::select! {
        _ = apply_in(&stuck, &locks, &request, |_| Ok(folder)) => panic!("it ended"),
        read = there => { read.unwrap(); }
    }

    let why = world.apply(&package).await.err().unwrap().message;
    let start = "A checkout already sits where this one would go. git did not finish";
    assert!(why.starts_with(start), "{why}");
    assert!(why.ends_with("Then hand off again."), "{why}");
    let command: Vec<&str> = why.split('`').nth(1).unwrap().split('\'').collect();
    let [_, repository, _, folder, _] = command[..] else {
        panic!("{why}");
    };
    world.git(
        Path::new(repository),
        &["worktree", "remove", "-f", "-f", folder],
    );
    let applied = world.apply(&package).await.unwrap();
    assert_eq!(applied.branch.as_deref(), Some("feature/move"));
    let listed = world.git(&world.there, &["worktree", "list", "--porcelain"]);
    assert!(!listed.contains("locked"), "{listed}");

    // Cut off later, when git had written the index: the lock is still there.
    let lock = ["worktree", "lock", "--reason", "t3-create-handoff", folder];
    world.git(Path::new(repository), &lock);
    let why = world.apply(&package).await.err().unwrap().message;
    let later = "A checkout already sits where this one would go. An earlier arrival was cut off";
    assert!(why.starts_with(later), "{why}");
    let command = format!("`git -C '{repository}' worktree remove -f -f '{folder}'`");
    assert!(why.contains(&command), "{why}");
}

/// A git that waits, at the command with the word `at`, until something is
/// written to the second pipe, and says that it is there on the first.
fn held_git(dir: &Path, at: &str) -> (PathBuf, PathBuf, PathBuf) {
    let [program, reached, go] = ["git", "reached", "go"].map(|it| dir.join(format!("{at}-{it}")));
    let made = Command::new("mkfifo").arg(&reached).arg(&go).status();
    assert!(made.unwrap().success());
    let script = format!(
        "#!/bin/sh\nfor word in \"$@\"; do\n  if [ \"$word\" = {at} ]; then echo > '{}'; read x < '{}'; fi\ndone\nexec git \"$@\"\n",
        reached.display(),
        go.display()
    );
    fs::write(&program, script).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    (program, reached, go)
}

/// The arrival in `there` of what one thread sends: its move, bundle and names.
fn sent_by<'a>(
    there: &'a str,
    (handoff_id, file, sent): &'a (&str, PathBuf, Bundle),
    stop: &'a CancellationToken,
) -> ApplyRequest<'a> {
    ApplyRequest {
        repo_root: there,
        handoff_id,
        bundle_path: file,
        bundle: sent,
        extras: &[],
        submodules: None,
        fenced: false,
        stop,
    }
}

/// Two threads on one branch that arrive together: each gets a folder of its
/// own, also when the second had come as far as the folder before the first one
/// added it, and finds it while the first is still being filled.
#[tokio::test]
async fn two_arrivals_at_once_get_a_folder_each() {
    let world = World::new();
    world.work();
    let thread = thread();
    let tip = world.git(&world.source, &["rev-parse", "HEAD"]);
    // A bundle names its refs after the move, so each thread sends its own.
    let ids = [HANDOFF, "fedcba9876543210"];
    let mut packed = Vec::new();
    for handoff_id in ids {
        let request = PackRequest {
            thread: &thread,
            cwd: world.source.to_str().unwrap(),
            handoff_id,
            confirming: false,
            extras: Vec::new(),
        };
        let package = pack_from(&world.repo(), &world.source, &tip, request).await;
        let package = package.unwrap();
        let file = world.dir.path().join(format!("{handoff_id}.bundle"));
        fs::write(&file, &package.bytes).unwrap();
        let sent = Bundle {
            attachment_id: "pending-bundle".to_owned(),
            branch: package.branch,
            tip: package.tip,
            snapshot: package.snapshot,
        };
        packed.push((handoff_id, file, sent));
    }
    let stop = CancellationToken::new();
    let held = |at| {
        let (program, reached, go) = held_git(world.dir.path(), at);
        let mut settings = GitSettings::new(environment(world.dir.path()));
        settings.program = program;
        let ids = Arc::new(CountingUuids::default());
        let repo = Repo::new(GitDriver::new(settings, ids).without_hooks());
        let there = tokio::task::spawn_blocking(move || fs::read(reached).unwrap());
        (repo, there, go)
    };
    let parent = world.dir.path().join("worktrees");
    let locks = KeyedLocks::default();
    let there = world.there.to_str().unwrap();
    let (one, other) = (
        sent_by(there, &packed[0], &stop),
        sent_by(there, &packed[1], &stop),
    );

    // The first one here has not added its worktree yet: it fetches the bundle.
    let (fetching, at_fetch, fetch_on) = held("fetch");
    let late = apply_in(&fetching, &locks, &other, |root| {
        Ok(folder_below(&parent, root, &other))
    });
    tokio::pin!(late);
    tokio::select! {
        _ = &mut late => panic!("it did not wait"),
        read = at_fetch => { read.unwrap(); }
    }
    // The other one adds its worktree and fills it.
    let (filling, at_checkout, checkout_on) = held("checkout");
    let early = apply_in(&filling, &locks, &one, |root| {
        Ok(folder_below(&parent, root, &one))
    });
    tokio::pin!(early);
    tokio::select! {
        _ = &mut early => panic!("it did not wait"),
        read = at_checkout => { read.unwrap(); }
    }

    let go = |pipe: PathBuf| tokio::task::spawn_blocking(move || fs::write(pipe, "\n").unwrap());
    go(fetch_on).await.unwrap();
    let late = late.await.map_err(|refusal| refusal.message).unwrap();
    go(checkout_on).await.unwrap();
    let early = early.await.map_err(|refusal| refusal.message).unwrap();

    let preferred = parent.join("there/feature-move");
    assert_eq!(Path::new(&early.worktree_path), preferred);
    let beside = parent.join("there/feature-move-fedcba98");
    assert_eq!(Path::new(&late.worktree_path), beside);
    for applied in [&early, &late] {
        let folder = Path::new(&applied.worktree_path);
        assert_eq!(world.status(folder), world.status(&world.source));
    }
    let listed = world.git(&world.there, &["worktree", "list", "--porcelain"]);
    assert!(!listed.contains("locked"), "{listed}");
}

/// A worktree of a thread that is being made again at the arrival's folder,
/// which was free when it was chosen, is not taken for one that was cut off.
#[tokio::test]
async fn what_comes_to_the_folder_after_it_is_chosen_is_named_without_a_command() {
    let world = World::new();
    world.work();
    let package = world.pack(Vec::new()).await.unwrap();
    let folder = world.worktree();
    // Made there before the arrival adds its own: a half worktree with a lock
    // of this server's, as a restore has it while git fills it.
    let program = world.dir.path().join("restoring-git");
    let script = format!(
        "#!/bin/sh\nfor word in \"$@\"; do\n  if [ \"$word\" = update-ref ] && [ ! -e '{folder}' ]; then\n    git -C '{there}' worktree add --quiet --no-checkout --detach '{folder}'\n    git -C '{there}' worktree lock --reason t3-create-restore '{folder}'\n  fi\ndone\nexec git \"$@\"\n",
        folder = folder.display(),
        there = world.there.display(),
    );
    fs::write(&program, script).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let mut settings = GitSettings::new(environment(world.dir.path()));
    settings.program = program;
    let ids = Arc::new(CountingUuids::default());
    let restoring = Repo::new(GitDriver::new(settings, ids).without_hooks());
    let file = world.dir.path().join("sent.bundle");
    fs::write(&file, &package.bytes).unwrap();
    let sent = (
        HANDOFF,
        file,
        Bundle {
            attachment_id: "pending-bundle".to_owned(),
            branch: package.branch,
            tip: package.tip,
            snapshot: package.snapshot,
        },
    );
    let stop = CancellationToken::new();
    let request = sent_by(world.there.to_str().unwrap(), &sent, &stop);

    let locks = KeyedLocks::default();
    let refused = apply_in(&restoring, &locks, &request, |_| Ok(folder.clone())).await;
    let why = refused.err().expect("it is not refused").message;
    assert_eq!(why, "A checkout already sits where this one would go.");
    // The other one's worktree is where it was.
    assert!(folder.join(".git").is_file());
}

/// An arrival that fails takes off its own lock only: a worktree that somebody
/// else locked is not removed.
#[tokio::test]
async fn what_somebody_else_locked_is_not_taken_back() {
    let world = World::new();
    world.work();
    let package = world.pack(Vec::new()).await.unwrap();
    let program = world.dir.path().join("locked-first");
    let script = format!(
        "#!/bin/sh\nfor word in \"$@\"; do\n  if [ \"$word\" = lock ]; then git -C '{}' worktree lock --reason theirs '{}'; fi\ndone\nexec git \"$@\"\n",
        world.there.display(),
        world.worktree().display(),
    );
    fs::write(&program, script).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let mut settings = GitSettings::new(environment(world.dir.path()));
    settings.program = program;
    let ids = Arc::new(CountingUuids::default());
    let theirs = Repo::new(GitDriver::new(settings, ids).without_hooks());
    let file = world.dir.path().join("sent.bundle");
    fs::write(&file, &package.bytes).unwrap();
    let sent = Bundle {
        attachment_id: "pending-bundle".to_owned(),
        branch: package.branch.clone(),
        tip: package.tip.clone(),
        snapshot: package.snapshot.clone(),
    };
    let request = ApplyRequest {
        repo_root: world.there.to_str().unwrap(),
        handoff_id: HANDOFF,
        bundle_path: &file,
        bundle: &sent,
        extras: &[],
        submodules: None,
        fenced: false,
        stop: &CancellationToken::new(),
    };
    let folder = world.worktree();
    let locks = KeyedLocks::default();
    let refused = apply_in(&theirs, &locks, &request, |_| Ok(folder)).await;
    assert!(refused.is_err());
    let listed = world.git(&world.there, &["worktree", "list", "--porcelain"]);
    assert!(listed.contains("locked theirs"), "{listed}");
    assert!(world.worktree().join(".git").is_file());
}

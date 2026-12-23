//! A run whose caller went away: git is asked to stop, and made to a second
//! later.

use std::io::BufRead;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use talia_git::{GitDriver, GitSettings, Invoke, wait_for_abandoned};

use crate::support::{Counter, driver, env};

/// Far longer than anything here takes: only a test that fails waits it out.
const LIMIT: Duration = Duration::from_secs(20);

struct Folder {
    _temp: tempfile::TempDir,
    root: PathBuf,
}

impl Folder {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        Self { _temp: temp, root }
    }

    fn shell(&self, script: &str) {
        let status = std::process::Command::new("sh")
            .args(["-c", &format!("set -e\n{script}")])
            .current_dir(&self.root)
            .env_clear()
            .envs(env(&self.root))
            .status()
            .unwrap();
        assert!(status.success(), "{script}");
    }

    /// A pipe for a script to open: the number it writes first, and when all
    /// that hold it open are gone.
    fn pipe(&self) -> (PathBuf, mpsc::Receiver<i32>, mpsc::Receiver<()>) {
        let pipe = self.root.join("pipe");
        self.shell("mkfifo pipe");
        let (first, started) = mpsc::channel();
        let (end, ended) = mpsc::channel();
        let path = pipe.clone();
        std::thread::spawn(move || {
            let file = std::fs::File::open(path).unwrap();
            let mut lines = std::io::BufReader::new(file).lines();
            let pid = lines.next().unwrap().unwrap().parse().unwrap();
            let _ = first.send(pid);
            for _ in lines {}
            let _ = end.send(());
        });
        (pipe, started, ended)
    }

    /// A driver whose git is `script`.
    fn scripted(&self, script: &str) -> GitDriver {
        let program = self.root.join("stand-in-git");
        std::fs::write(&program, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut settings = GitSettings::new(env(&self.root));
        settings.program = program;
        GitDriver::new(settings, Arc::new(Counter::default()))
    }
}

async fn run(git: GitDriver, cwd: PathBuf, args: &'static [&'static str]) {
    let ran = git.run(Invoke::new("test", &cwd, args)).await;
    panic!("the run ended: {ran:?}");
}

/// Not reaped either: a zombie is still listed.
fn gone(pid: i32) -> bool {
    !Path::new(&format!("/proc/{pid}")).exists()
}

/// Starts `args` in a repository whose `script` stops git and writes its id,
/// gives the run up while git holds the index, and lets git go on.
///
/// Stopped, git cannot act on SIGTERM before it is let go: one that is also
/// sent SIGKILL at once dies with its lock, every time.
async fn given_up(folder: &Folder, args: &'static [&'static str], script: &str) {
    let (pipe, started, _ended) = folder.pipe();
    let stop = format!(
        "kill -STOP $PPID; echo $PPID > '{}'; exec sleep 30",
        pipe.display()
    );
    std::fs::write(folder.root.join("stop"), format!("#!/bin/sh\n{stop}\n")).unwrap();
    folder.shell(&format!("chmod +x stop\n{script}"));
    let lock = folder.root.join(".git/index.lock");
    let git = driver(env(&folder.root));
    let running = tokio::spawn(run(git, folder.root.clone(), args));
    let pid = tokio::task::spawn_blocking(move || started.recv_timeout(LIMIT).unwrap())
        .await
        .unwrap();
    assert!(lock.exists(), "git does not hold the index");

    running.abort();
    assert!(running.await.unwrap_err().is_cancelled());
    let _ = std::process::Command::new("kill")
        .args(["-CONT", &pid.to_string()])
        .stderr(std::process::Stdio::null())
        .status();

    assert!(wait_for_abandoned(LIMIT));
    assert!(gone(pid));
    assert!(!lock.exists(), "git left its lock");
}

fn repository() -> Folder {
    let folder = Folder::new();
    folder.shell(
        "git -c init.defaultBranch=main init -q
         git config user.name Test && git config user.email test@example.com
         echo one > a.txt && git add a.txt && git commit -qm base",
    );
    folder
}

#[tokio::test]
async fn a_dropped_add_leaves_no_index_lock() {
    let folder = repository();
    given_up(
        &folder,
        &["add", "a.txt"],
        "git config filter.slow.clean \"$PWD/stop\"
         echo '*.txt filter=slow' > .git/info/attributes
         echo two > a.txt",
    )
    .await;
    folder.shell("git config --unset filter.slow.clean && git add a.txt");
}

#[tokio::test]
async fn a_dropped_commit_leaves_no_index_lock() {
    let folder = repository();
    given_up(
        &folder,
        &["commit", "-qam", "two"],
        "cp stop .git/hooks/pre-commit && echo two > a.txt",
    )
    .await;
    folder.shell("rm .git/hooks/pre-commit && git commit -qam two");
}

/// The script of a program that ignores SIGTERM and holds `pipe` open.
fn ignoring(pipe: &Path) -> String {
    format!(
        "trap '' TERM; exec 3> '{}'; echo $$ >&3; exec sleep 30",
        pipe.display()
    )
}

/// Gives up a run of `script` once it has written to `pipe`, and says how long
/// its holders lasted, with the id it wrote.
async fn lasted(
    folder: &Folder,
    script: &str,
    started: mpsc::Receiver<i32>,
    ended: mpsc::Receiver<()>,
) -> (i32, Duration) {
    let git = folder.scripted(script);
    let running = tokio::spawn(run(git, folder.root.clone(), &[]));
    let pid = tokio::task::spawn_blocking(move || started.recv_timeout(LIMIT).unwrap())
        .await
        .unwrap();
    let given_up = Instant::now();
    running.abort();
    assert!(running.await.unwrap_err().is_cancelled());
    tokio::task::spawn_blocking(move || ended.recv_timeout(LIMIT).unwrap())
        .await
        .unwrap();
    let lasted = given_up.elapsed();
    assert!(wait_for_abandoned(LIMIT));
    (pid, lasted)
}

/// The grace, less what the clocks of two processes may differ by.
const GRACE: Duration = Duration::from_millis(900);

#[tokio::test]
async fn a_program_that_ignores_sigterm_is_gone_after_the_grace() {
    let folder = Folder::new();
    let (pipe, started, ended) = folder.pipe();
    let (pid, lasted) = lasted(&folder, &ignoring(&pipe), started, ended).await;
    assert!(lasted >= GRACE, "{lasted:?}");
    assert!(gone(pid));
}

/// A hook or a credential helper that stays after git has ended.
#[tokio::test]
async fn a_helper_that_ignores_sigterm_is_gone_after_the_grace() {
    let folder = Folder::new();
    let (pipe, started, ended) = folder.pipe();
    let script = format!(
        "exec 3> '{}'; (trap '' TERM; echo $$ >&3; exec sleep 30) & wait",
        pipe.display()
    );
    let (pid, lasted) = lasted(&folder, &script, started, ended).await;
    assert!(lasted >= GRACE, "{lasted:?}");
    assert!(gone(pid));
}

/// As the server ends: the run is dropped by the runtime itself.
#[test]
fn a_runtime_that_ends_still_ends_the_program() {
    let folder = Folder::new();
    let (pipe, started, ended) = folder.pipe();
    let git = folder.scripted(&ignoring(&pipe));
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.spawn(run(git, folder.root.clone(), &[]));
    let pid = started.recv_timeout(LIMIT).unwrap();

    // Long, for a machine under load: it ends as soon as the run is dropped.
    runtime.shutdown_timeout(LIMIT);
    assert!(wait_for_abandoned(LIMIT));

    assert!(gone(pid));
    ended.recv_timeout(LIMIT).unwrap();
}

//! The binary in a temporary home.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::watch;

/// What opens the test session.
pub const SECRET: &str = "a secret of this test run";

/// Nothing here should take this long; a test that waits longer has failed.
pub const PATIENCE: Duration = Duration::from_secs(30);

/// A home folder and the folders in it. Removed when dropped.
pub struct Home {
    dir: TempDir,
}

impl Home {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().expect("a temporary folder");
        for name in ["home", "project"] {
            std::fs::create_dir(dir.path().join(name)).expect("a folder");
        }
        Self { dir }
    }

    /// The folder that holds all the others.
    pub fn path(&self) -> &Path {
        self.dir.path()
    }

    pub fn base_dir(&self) -> PathBuf {
        self.dir.path().join("base")
    }

    pub fn state_dir(&self) -> PathBuf {
        self.base_dir().join("userdata")
    }

    pub fn project(&self) -> PathBuf {
        self.dir.path().join("project")
    }
}

/// The lines a server has written, as they come.
#[derive(Clone)]
pub struct Log(watch::Receiver<Vec<String>>);

impl Log {
    fn follow(output: impl tokio::io::AsyncRead + Send + Unpin + 'static) -> Self {
        let (sender, lines) = watch::channel(Vec::new());
        tokio::spawn(async move {
            let mut output = BufReader::new(output).lines();
            while let Ok(Some(line)) = output.next_line().await {
                sender.send_modify(|lines| lines.push(line));
            }
        });
        Self(lines)
    }

    /// The first line for which `pick` answers, waiting for it. None when the
    /// server ended without one.
    pub async fn wait<T>(&mut self, pick: impl Fn(&str) -> Option<T>) -> Option<T> {
        loop {
            let found = self
                .0
                .borrow_and_update()
                .iter()
                .find_map(|line| pick(line));
            if found.is_some() || self.0.changed().await.is_err() {
                return found;
            }
        }
    }

    pub fn text(&self) -> String {
        self.0.borrow().join("\n")
    }

    /// The server's own list of what clients did not get: see `methods.rs`.
    pub fn method_problems(&self) -> Vec<String> {
        const MARKS: [&str; 4] = ["missing  ", "refused  ", "failed   ", "defect   "];
        self.0
            .borrow()
            .iter()
            .filter(|line| !line.contains("clients called methods"))
            .filter_map(|line| {
                let at = MARKS.iter().find_map(|mark| line.find(mark))?;
                Some(line[at..].to_owned())
            })
            .collect()
    }
}

pub struct Server {
    child: Child,
    pub origin: String,
    pub log: Log,
}

pub fn command(home: &Home) -> Command {
    command_on(home, "0")
}

pub fn command_on(home: &Home, port: &str) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_talia"));
    // Nothing of the shell: it may belong to an agent of a live server.
    command
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", home.dir.path().join("home"))
        .env("TALIA_TEST_SESSION", SECRET)
        .arg("serve")
        .arg(format!("--port={port}"))
        .arg("--base-dir")
        .arg(home.base_dir())
        .arg(home.project())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    command
}

impl Server {
    pub async fn start(home: &Home) -> Self {
        Self::spawn(command(home)).await
    }

    pub async fn spawn(mut command: Command) -> Self {
        let mut child = command.spawn().expect("the server starts");
        let mut log = Log::follow(child.stderr.take().expect("a pipe"));
        let ready = log.wait(|line| Some(line.split_once("ready on ")?.1.to_owned()));
        let origin = tokio::time::timeout(PATIENCE, ready).await.ok().flatten();
        let Some(origin) = origin else {
            panic!("the server did not get ready:\n{}", log.text());
        };
        Self { child, origin, log }
    }

    /// Where the way in is printed; the command must have piped it.
    pub fn take_stdout(&mut self) -> tokio::process::ChildStdout {
        self.child.stdout.take().expect("a pipe")
    }

    pub fn signal(&self, signal: rustix::process::Signal) {
        let pid = self.child.id().expect("the server runs");
        let pid = i32::try_from(pid)
            .ok()
            .and_then(rustix::process::Pid::from_raw)
            .expect("a pid");
        rustix::process::kill_process(pid, signal).expect("the signal is sent");
    }

    pub async fn exit_code(&mut self) -> Option<i32> {
        let exit = tokio::time::timeout(PATIENCE, self.child.wait()).await;
        exit.unwrap_or_else(|_| panic!("the server did not stop:\n{}", self.log.text()))
            .expect("an exit status")
            .code()
    }

    /// Without a chance to put anything in order.
    pub async fn kill(mut self) {
        self.signal(rustix::process::Signal::KILL);
        assert_eq!(self.exit_code().await, None);
    }

    pub async fn stop(mut self) {
        self.signal(rustix::process::Signal::TERM);
        assert_eq!(self.exit_code().await, Some(0), "{}", self.log.text());
    }
}

pub fn mode(path: &Path) -> String {
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(path)
        .expect("it exists")
        .permissions()
        .mode();
    format!("{:o}", mode & 0o777)
}

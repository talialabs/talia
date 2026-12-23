//! The binary in a temporary home.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use talia_store::rusqlite::{Connection, OpenFlags};
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::watch;

/// What opens the test session.
pub const SECRET: &str = "a secret of this test run";

/// Nothing here should take this long; a test that waits longer has failed.
pub const PATIENCE: Duration = Duration::from_secs(30);

/// How long [`Server::stop`] lets the queued work run before it stops anyway.
const SETTLE: Duration = Duration::from_secs(10);

/// A home folder and the folders in it. Removed when dropped.
pub struct Home {
    dir: TempDir,
}

impl Home {
    pub fn new() -> Self {
        // By its own name: macOS reaches the temporary folder through a link.
        let top = std::env::temp_dir()
            .canonicalize()
            .expect("a temporary folder");
        let dir = tempfile::tempdir_in(top).expect("a temporary folder");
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
    pub fn follow(output: impl tokio::io::AsyncRead + Send + Unpin + 'static) -> Self {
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
    /// Where its database is, for a server that [`Server::start`] started.
    database: Option<PathBuf>,
}

/// The machine's `PATH`, with a `codex` and an `agy` in front that only fail:
/// the server asks each agent it finds for its account and models.
pub fn path() -> String {
    let real = std::env::var("PATH").unwrap_or_default();
    format!("{}/tests/no-agents:{real}", env!("CARGO_MANIFEST_DIR"))
}

/// [`command`] with agents in scopes of a systemd that is two scripts. `PATH`
/// is their folder and nothing else, so that no test gets to the real one.
#[cfg(target_os = "linux")]
pub fn command_with_scopes(home: &Home) -> (Command, talia_agent_scope::scripted::Scripted) {
    let folder = home.path().join("systemd");
    std::fs::create_dir_all(&folder).expect("a folder");
    let systemd = talia_agent_scope::scripted::Scripted::new(&folder).expect("the scripts");
    let git = std::env::split_paths(&path())
        .map(|folder| folder.join("git"))
        .find(|git| git.is_file())
        .expect("git");
    std::os::unix::fs::symlink(git, systemd.bin().join("git")).expect("a link");
    // The server asks the login shell for more folders; this one has none. It
    // is named `sh`, so that it is asked in a way that needs no `printenv` on
    // `PATH`: without an answer the account's real shell would be asked.
    let shell = "#!/bin/sh\nfor last; do :; done\nexec /bin/sh -c \"$last\"\n";
    let shell = systemd.program("../sh", shell).expect("a shell");
    let mut command = command(home);
    command
        .env("PATH", systemd.bin())
        .env("SHELL", shell)
        .env("XDG_RUNTIME_DIR", home.path())
        .env("DBUS_SESSION_BUS_ADDRESS", bus(home))
        .env(talia_agent_scope::SWITCH, "1");
    (command, systemd)
}

#[cfg(target_os = "linux")]
fn bus(home: &Home) -> String {
    format!("unix:path={}/no-bus", home.path().display())
}

/// [`Server::spawn`] with what [`command_with_scopes`] gives, once it is sure
/// that the server, however it got its environment, finds only the scripts.
#[cfg(target_os = "linux")]
pub async fn spawn_with_scopes(home: &Home) -> (Server, talia_agent_scope::scripted::Scripted) {
    let (command, systemd) = command_with_scopes(home);
    let server = Server::spawn(command).await;
    let environ = std::fs::read(format!("/proc/{}/environ", server.pid())).expect("the variables");
    let environ = String::from_utf8_lossy(&environ).into_owned();
    let value = |name: &str| {
        let mut all = environ.split('\0').filter_map(|it| it.split_once('='));
        all.find(|(key, _)| *key == name).map(|(_, value)| value)
    };
    let folders = value("PATH").map(|path| {
        let real = path.split(':').filter(|folder| !is_name(folder));
        real.collect::<Vec<_>>().join(":")
    });
    assert_eq!(
        folders.as_deref(),
        systemd.bin().to_str(),
        "{:?}",
        value("PATH")
    );
    assert_eq!(value("XDG_RUNTIME_DIR"), home.path().to_str());
    assert_eq!(value("DBUS_SESSION_BUS_ADDRESS"), Some(&*bus(home)));
    (server, systemd)
}

/// One of the names in `PATH` that lead nowhere until a folder is found.
#[cfg(target_os = "linux")]
pub fn is_name(folder: &str) -> bool {
    folder.contains("/talia-login-path/")
}

/// Names no folder of its own: see the script.
const MAC_SHELL: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/mac-shell/bash");

pub fn command(home: &Home) -> Command {
    command_on(home, "0")
}

pub fn command_on(home: &Home, port: &str) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_talia"));
    // Nothing of the shell: it may belong to an agent of a live server.
    command
        .env_clear()
        .env("PATH", path())
        .env("HOME", home.dir.path().join("home"))
        .env("TALIA_TEST_SESSION", SECRET)
        // No test downloads the model manifest.
        .env("TALIA_MODEL_MANIFEST_URL", "")
        // Nor asks the machine's systemd for a scope.
        .env(talia_agent_scope::SWITCH, "")
        .arg("serve")
        .arg(format!("--port={port}"))
        .arg("--base-dir")
        .arg(home.base_dir())
        .arg(home.project())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if cfg!(target_os = "macos") {
        command
            .env("SHELL", MAC_SHELL)
            .env("BASH_SILENCE_DEPRECATION_WARNING", "1");
    }
    command
}

impl Server {
    pub async fn start(home: &Home) -> Self {
        Self::start_as(home, command(home)).await
    }

    /// As [`Server::start`], with a [`command`] that the test has changed.
    pub async fn start_as(home: &Home, command: Command) -> Self {
        let mut server = Self::spawn(command).await;
        server.database = Some(home.state_dir().join("statev2.sqlite"));
        server
    }

    pub async fn spawn(mut command: Command) -> Self {
        let mut child = command.spawn().expect("the server starts");
        let mut log = Log::follow(child.stderr.take().expect("a pipe"));
        let ready = log.wait(|line| Some(line.split_once("ready on ")?.1.to_owned()));
        let origin = tokio::time::timeout(PATIENCE, ready).await.ok().flatten();
        let Some(origin) = origin else {
            panic!("the server did not get ready:\n{}", log.text());
        };
        Self {
            child,
            origin,
            log,
            database: None,
        }
    }

    /// Where the way in is printed; the command must have piped it.
    pub fn take_stdout(&mut self) -> tokio::process::ChildStdout {
        self.child.stdout.take().expect("a pipe")
    }

    pub fn pid(&self) -> u32 {
        self.child.id().expect("the server runs")
    }

    pub fn signal(&self, signal: rustix::process::Signal) {
        let pid = self.pid();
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

    /// Waits until two looks in a row find no work: an effect that ends can
    /// queue the next one a moment later.
    async fn settle(&self) {
        let Some(database) = self.database.as_deref() else {
            return;
        };
        let idle = async {
            let mut quiet = 0;
            while quiet < 2 {
                tokio::time::sleep(Duration::from_millis(20)).await;
                quiet = if work_left(database) { 0 } else { quiet + 1 };
            }
        };
        // Work that never ends is for the test's own checks to report.
        let _ = tokio::time::timeout(SETTLE, idle).await;
    }

    /// Without a chance to put anything in order.
    pub async fn kill(mut self) {
        self.signal(rustix::process::Signal::KILL);
        assert_eq!(self.exit_code().await, None);
    }

    /// Stops the server in order, once the work it has queued is done.
    ///
    /// A stop leaves effects that no worker has taken to the next server, as
    /// upstream's does. A test that then looks for work that did not succeed
    /// would find them, or not, by how busy the machine is.
    pub async fn stop(mut self) {
        self.settle().await;
        self.signal(rustix::process::Signal::TERM);
        assert_eq!(self.exit_code().await, Some(0), "{}", self.log.text());
    }
}

/// Whether an effect runs or is due. Nobody runs the ones left out here.
fn work_left(database: &Path) -> bool {
    const QUERY: &str = "SELECT EXISTS (SELECT 1 FROM orchestration_v2_effect_outbox \
         WHERE (status = 'running' OR (status = 'pending' \
             AND available_at <= strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))) \
           AND effect_type NOT IN ('preview.cleanup', 'thread-content.purge'))";
    let read = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .and_then(|database| database.query_row(QUERY, [], |row| row.get(0)));
    // A database that is busy or not there yet says nothing.
    read.unwrap_or(false)
}

pub fn mode(path: &Path) -> String {
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(path)
        .expect("it exists")
        .permissions()
        .mode();
    format!("{:o}", mode & 0o777)
}

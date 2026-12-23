//! A server that is killed, seen as a Mac sees it too: what is left to run is
//! this test binary, which is not Apple's, so a Mac shows its mark. `crash.rs`
//! has the rest, by `/proc`.

use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

use talia_codex_client::{Command, PROCESS_MARKER, spawn};

/// Where the server finds its script and leaves its processes' numbers.
const SERVER: &str = "TALIA_TEST_ORPHANS_SERVER";
/// Set on the processes that are to stay until they are ended.
const SLEEPS: &str = "TALIA_TEST_ORPHANS_SLEEPS";
/// This binary, for the script.
const SLEEPER: &str = "TALIA_TEST_ORPHANS_SLEEPER";

const ASLEEP: [&str; 4] = ["orphans::sleeps", "--exact", "--ignored", "--nocapture"];

/// Codex: a command in its group and one that leads a session of its own.
const HANGS: &str = r#"trap '' HUP INT TERM
sleeps() { exec "$TALIA_TEST_ORPHANS_SLEEPER" orphans::sleeps --exact --ignored >/dev/null; }
(sleeps) &
echo $! >within
perl -MPOSIX -e 'POSIX::setsid(); exec @ARGV' "$TALIA_TEST_ORPHANS_SLEEPER" \
    orphans::sleeps --exact --ignored >/dev/null &
echo $! >away
echo $$ >codex
for _ in 1 2 3 4 5 6; do sleep 10; done
"#;

#[test]
#[ignore = "what the other tests start"]
fn sleeps() {
    if std::env::var_os(SLEEPS).is_some() {
        // Until it is killed.
        std::thread::park();
    }
}

/// The part of the killed server. Without the variable this is no test.
#[tokio::test]
async fn the_server() {
    let Some(folder) = std::env::var_os(SERVER).map(PathBuf::from) else {
        return;
    };
    let path = std::env::var_os("PATH").unwrap();
    let sleeper = std::env::current_exe().unwrap().into_os_string();
    let env = [("PATH", path), (SLEEPER, sleeper), (SLEEPS, "1".into())];
    let command = Command {
        program: "/bin/sh".to_owned(),
        args: vec!["codex.sh".to_owned(), "app-server".to_owned()],
        env: env.map(|(name, value)| (name.into(), value)).into(),
        cwd: Some(folder.clone()),
        marker: std::fs::read_to_string(folder.join("marker")).unwrap(),
    };
    let connection = spawn(&command).unwrap();
    connection.control.wait().await;
    std::future::pending::<()>().await;
}

struct Server {
    folder: tempfile::TempDir,
    marker: String,
    process: Child,
}

impl Server {
    fn start() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let marker = format!("orphans-{}", folder.path().display());
        std::fs::write(folder.path().join("codex.sh"), HANGS).unwrap();
        std::fs::write(folder.path().join("marker"), &marker).unwrap();
        let process = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["orphans::the_server", "--exact", "--nocapture"])
            .env(SERVER, folder.path())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        Self {
            folder,
            marker,
            process,
        }
    }

    /// The number that the script wrote down, once it did.
    fn pid(&self, name: &str) -> u32 {
        let path = self.folder.path().join(name);
        let read = || std::fs::read_to_string(&path).unwrap_or_default();
        until(name, || read().ends_with('\n'));
        read().trim().parse().unwrap()
    }

    fn is_watched(&self) -> bool {
        let said = ps(&["-A", "-ww", "-o", "command="]);
        said.lines()
            .any(|line| line.contains("talia-codex-watch") && line.contains(&self.marker))
    }

    /// `kill -9`, and waits until nobody looks for its processes any more.
    fn crash(&mut self) {
        until("the watcher", || self.is_watched());
        self.process.kill().unwrap();
        self.process.wait().unwrap();
        until("the end of the watcher", || !self.is_watched());
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

fn until(what: &str, is: impl Fn() -> bool) {
    let asked = Instant::now();
    while !is() {
        assert!(asked.elapsed() < Duration::from_secs(40), "no {what}");
        std::thread::yield_now();
    }
}

fn ps(args: &[&str]) -> String {
    let said = std::process::Command::new("ps").args(args).output();
    String::from_utf8_lossy(&said.expect("ps").stdout).into_owned()
}

fn is_running(pid: u32) -> bool {
    let state = ps(&["-o", "stat=", "-p", &pid.to_string()]);
    !state.trim().is_empty() && !state.trim().starts_with('Z')
}

/// A process of somebody else's, which the test ends.
struct Other(Child);

impl Other {
    fn start(program: &Path, args: &[&str], mark: Option<&str>) -> Self {
        let mut command = std::process::Command::new(program);
        command.args(ASLEEP).args(args).env(SLEEPS, "1");
        if let Some(mark) = mark {
            command.env(PROCESS_MARKER, mark);
        }
        Self(command.stdout(Stdio::null()).spawn().unwrap())
    }
}

impl Drop for Other {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn a_killed_server_leaves_nothing() {
    let mut server = Server::start();
    let all = ["codex", "within", "away"].map(|name| server.pid(name));
    assert!(all.into_iter().all(is_running));
    server.crash();
    assert_eq!(all.map(is_running), [false; 3]);
}

#[test]
fn the_codex_of_a_person_goes_on() {
    let mut server = Server::start();
    let codex = server.pid("codex");
    let own = std::env::current_exe().unwrap();
    let mark = format!("{PROCESS_MARKER}={}", server.marker);
    let longer = format!("{}0", server.marker);
    let mut others = [
        Other::start(&own, &[], None),
        // What only looks like the mark.
        Other::start(&own, &["--skip", &mark], None),
        Other::start(&own, &[], Some(&longer)),
    ];
    server.crash();
    assert!(!is_running(codex));
    for other in &mut others {
        assert!(other.0.try_wait().unwrap().is_none());
    }
}

/// An app that the agent opened is the person's; a job that launchd holds is not.
#[cfg(target_os = "macos")]
#[test]
fn an_app_that_codex_opened_goes_on() {
    let mut server = Server::start();
    let codex = server.pid("codex");
    let folder = tempfile::tempdir().unwrap();
    let folder = folder.path().canonicalize().unwrap();
    let bundle = folder.join("Some.app/Contents/MacOS");
    std::fs::create_dir_all(&bundle).unwrap();
    let [app, job] = [bundle.join("Some"), folder.join("job")].map(|program| {
        std::fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
        // The shell ends at once, and launchd takes what it started.
        let script = "\"$0\" orphans::sleeps --exact --ignored >/dev/null 2>&1 & echo $!";
        let said = std::process::Command::new("/bin/sh")
            .args(["-c", script])
            .arg(&program)
            .env(SLEEPS, "1")
            .env(PROCESS_MARKER, &server.marker)
            .output()
            .unwrap();
        let pid = String::from_utf8_lossy(&said.stdout).trim().parse::<u32>();
        pid.unwrap()
    });
    until("the orphans", || is_running(app) && is_running(job));
    server.crash();
    assert_eq!([codex, job].map(is_running), [false; 2]);
    assert!(is_running(app), "the app is the person's");
    end(app);
}

#[cfg(target_os = "macos")]
fn end(pid: u32) {
    let pid = i32::try_from(pid)
        .ok()
        .and_then(rustix::process::Pid::from_raw);
    rustix::process::kill_process(pid.unwrap(), rustix::process::Signal::KILL).unwrap();
}

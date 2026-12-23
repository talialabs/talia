//! A server that is killed with `kill -9`: this test binary once more, as a
//! process of its own, with a script in the place of Codex.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

use talia_codex_client::{Command, PROCESS_MARKER, spawn};

/// Where the server finds its script and leaves its processes' numbers.
const SERVER: &str = "TALIA_TEST_CODEX_SERVER";

/// Hangs: neither the end of its stdin nor a signal but SIGKILL ends it. One
/// command leads a session, as Codex starts them. Two are in Codex's own group and
/// hide their environment, as Codex itself does; the name of one has a line break
/// and looks like the end of another process's name.
const HANGS: &str = r#"trap '' HUP INT TERM
setsid sh -c 'echo $$ >away; exec sleep 60' &
env -i PATH="$PATH" sh -c 'echo $$ >hidden; exec sleep 60' &
odd='a) S 1
b) S 1'
ln -s /bin/sh "$odd"
env -i PATH="$PATH" "./$odd" -c 'echo $$ >odd; for _ in 1 2 3 4 5 6; do sleep 10; done' &
echo $$ >codex
for _ in 1 2 3 4 5 6; do sleep 10; done
"#;

/// The part of the killed server. Without the variable this is no test.
#[tokio::test]
async fn the_server() {
    let Some(folder) = std::env::var_os(SERVER).map(PathBuf::from) else {
        return;
    };
    let command = Command {
        program: "/bin/sh".to_owned(),
        args: vec!["codex.sh".to_owned(), "app-server".to_owned()],
        env: std::env::vars_os()
            .filter(|(name, _)| name == "PATH")
            .collect(),
        cwd: Some(folder.clone()),
        marker: std::fs::read_to_string(folder.join("marker")).unwrap(),
    };
    let connection = spawn(&command).unwrap();
    let control = &connection.control;
    let close = async {
        while !folder.join("close").exists() {
            tokio::task::yield_now().await;
        }
        control.close().await;
    };
    tokio::join!(control.wait(), async {
        tokio::select! { _ = control.wait() => {}, () = close => {} }
    });
    std::fs::write(folder.join("ended"), "").unwrap();
    std::future::pending::<()>().await;
}

struct Server {
    folder: tempfile::TempDir,
    marker: String,
    process: Child,
}

impl Server {
    fn start(script: &str) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let marker = format!("crash-{}", folder.path().display());
        std::fs::write(folder.path().join("codex.sh"), script).unwrap();
        std::fs::write(folder.path().join("marker"), &marker).unwrap();
        let process = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["crash::the_server", "--exact", "--nocapture"])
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

    /// The number that a process of the script wrote down, once it did.
    fn pid(&self, name: &str) -> u32 {
        let path = self.folder.path().join(name);
        let read = || std::fs::read_to_string(&path).unwrap_or_default();
        until(name, || read().ends_with('\n'));
        read().trim().parse().unwrap()
    }

    fn watcher(&self) -> Option<u32> {
        let processes = std::fs::read_dir("/proc").unwrap().flatten();
        let mut watchers = processes.filter(|entry| {
            let line = std::fs::read(entry.path().join("cmdline")).unwrap_or_default();
            contains(&line, b"talia-codex-watch") && contains(&line, self.marker.as_bytes())
        });
        // Its subshells have the same command line, and higher numbers mostly.
        watchers.find_map(|entry| entry.file_name().to_str()?.parse().ok())
    }

    fn is_watched(&self) -> bool {
        self.watcher().is_some()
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

fn contains(text: &[u8], part: &[u8]) -> bool {
    text.windows(part.len()).any(|it| it == part)
}

fn until(what: &str, is: impl Fn() -> bool) {
    let asked = Instant::now();
    while !is() {
        assert!(asked.elapsed() < Duration::from_secs(40), "no {what}");
        std::thread::yield_now();
    }
}

fn is_running(pid: u32) -> bool {
    let said = std::process::Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .expect("ps");
    let state = String::from_utf8_lossy(&said.stdout);
    !state.trim().is_empty() && !state.trim().starts_with('Z')
}

/// A process of somebody else's, which the test ends.
struct Other(Child);

impl Other {
    fn start(folder: &Path, name: &str, args: &[&str], env: &[(&str, &str)]) -> Self {
        let program = folder.join(name);
        std::os::unix::fs::symlink("/bin/sh", &program).unwrap();
        let env: BTreeMap<_, _> = env.iter().copied().collect();
        let child = std::process::Command::new(program)
            .args(["-c", "read -r _"])
            .args(args)
            .envs(env)
            .stdin(Stdio::piped())
            .spawn();
        Self(child.unwrap())
    }
}

impl Drop for Other {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn a_killed_server_leaves_no_codex_and_no_command() {
    let mut server = Server::start(HANGS);
    let all = ["codex", "away", "hidden", "odd"].map(|name| server.pid(name));
    assert!(all.into_iter().all(is_running));
    server.crash();
    assert_eq!(all.map(is_running), [false; 4]);
}

/// A git that gets SIGTERM removes `.git/index.lock`; one that is killed does not.
#[test]
fn a_command_can_take_its_lock_away() {
    let git = "sh -c 'trap \"rm $0.lock; exit\" TERM; : >$0.lock; echo $$ >$0; \
               for _ in 1 2 3 4 5 6; do sleep 10 & wait; done'";
    let script = format!("setsid {git} away &\n{git} within &\n{HANGS}")
        .replace(">away; exec", ">other; exec");
    let mut server = Server::start(&script);
    let all = ["codex", "away", "within", "other"].map(|name| server.pid(name));
    let lock = |name: &str| server.folder.path().join(name).exists();
    assert!(lock("away.lock") && lock("within.lock"));
    server.crash();
    let lock = |name: &str| server.folder.path().join(name).exists();
    assert!(!lock("away.lock") && !lock("within.lock"));
    assert_eq!(all.map(is_running), [false; 4]);
}

/// The watcher has seen the SIGTERM of `close` too.
#[test]
fn a_server_killed_while_it_closes_codex_leaves_nothing() {
    let script = HANGS.replace("echo $$ >codex", "trap 'echo >asked' TERM\necho $$ >codex");
    let mut server = Server::start(&script);
    let all = ["codex", "away", "hidden", "odd"].map(|name| server.pid(name));
    until("the watcher", || server.is_watched());
    std::fs::write(server.folder.path().join("close"), "").unwrap();
    let asked = server.folder.path().join("asked");
    until("the SIGTERM", || asked.exists());
    server.crash();
    assert_eq!(all.map(is_running), [false; 4]);
}

/// What starts while the others are ended is ended too.
#[test]
fn a_command_that_keeps_starting_others_is_ended() {
    let many =
        "setsid sh -c 'echo $$ >many; for _ in $(seq 500); do sleep 20 & sleep 0.02; done' &\n";
    let script = HANGS.replace("echo $$ >codex", &format!("{many}echo $$ >codex"));
    let mut server = Server::start(&script);
    server.pid("many");
    server.pid("codex");
    server.crash();
    let mark = format!("{PROCESS_MARKER}={}", server.marker);
    let left = std::fs::read_dir("/proc")
        .unwrap()
        .flatten()
        .filter(|entry| {
            let environ = std::fs::read(entry.path().join("environ"));
            environ.is_ok_and(|it| contains(&it, mark.as_bytes()))
        });
    assert_eq!(left.count(), 0);
}

#[test]
fn a_watcher_that_was_killed_is_started_again() {
    let mut server = Server::start(HANGS);
    let all = ["codex", "away", "hidden", "odd"].map(|name| server.pid(name));
    until("the watcher", || server.is_watched());
    let first = server.watcher().unwrap();
    end(first);
    until("another watcher", || {
        server.watcher().is_some_and(|it| it != first)
    });
    assert_eq!(all.map(is_running), [true; 4]);
    server.crash();
    assert_eq!(all.map(is_running), [false; 4]);
}

/// A number that was one of ours and is another program's by now, as when the
/// kernel gives it out again: numbers are not remembered, only the mark counts.
#[test]
fn a_number_that_was_used_again_is_left_alone() {
    let script = HANGS.replace("exec sleep 60' &\nenv", "exec env -i sleep 60' &\nenv");
    assert_ne!(script, HANGS);
    let mut server = Server::start(&script);
    let (codex, again) = (server.pid("codex"), server.pid("away"));
    let environ = format!("/proc/{again}/environ");
    until("other program", || {
        std::fs::read(&environ).is_ok_and(|it| it.is_empty()) && is_running(again)
    });
    server.crash();
    assert!(!is_running(codex));
    assert!(is_running(again));
    end(again);
}

/// The group's number cannot be someone else's while the watcher runs, because it
/// is in the group. When the app-server has ended there is no watcher any more.
#[test]
fn nobody_watches_an_app_server_that_has_ended() {
    let script = "echo $$ >codex\nuntil [ -e go ]; do sleep 0.01; done\n";
    let server = Server::start(script);
    server.pid("codex");
    until("the watcher", || server.is_watched());
    std::fs::write(server.folder.path().join("go"), "").unwrap();
    until("the end", || server.folder.path().join("ended").exists());
    until("the end of the watcher", || !server.is_watched());
}

#[test]
fn another_talia_keeps_its_own() {
    let mut first = Server::start(HANGS);
    let mut second = Server::start(HANGS);
    let names = ["codex", "away", "hidden", "odd"];
    let theirs = names.map(|name| first.pid(name));
    let others = names.map(|name| second.pid(name));
    until("the second watcher", || second.is_watched());
    first.crash();
    assert_eq!(theirs.map(is_running), [false; 4]);
    assert_eq!(others.map(is_running), [true; 4]);
    assert!(second.is_watched());
    second.crash();
    assert_eq!(others.map(is_running), [false; 4]);
}

#[test]
fn the_codex_of_t3_code_and_of_a_person_go_on() {
    let mut server = Server::start(HANGS);
    let codex = server.pid("codex");
    let folder = tempfile::tempdir().unwrap();
    let at = |name: &str| {
        let path = folder.path().join(name);
        std::fs::create_dir(&path).unwrap();
        path
    };
    let mark = format!("{PROCESS_MARKER}={}", server.marker);
    let longer = format!("{}0", server.marker);
    let mut others = [
        // T3 Code's, also one that another agent's talia started.
        Other::start(
            &at("t3"),
            "codex",
            &["codex", "app-server"],
            &[("T3CODE_HOME", "/home/someone/.t3")],
        ),
        // A person's, in a terminal, in the same folder.
        Other::start(server.folder.path(), "codex-cli", &["codex.sh"], &[]),
        // What only looks like the mark.
        Other::start(&at("argument"), "codex", &["codex", &mark], &[]),
        Other::start(&at("value"), "codex", &["codex"], &[("NOTE", &mark)]),
        Other::start(
            &at("longer"),
            "codex",
            &["codex"],
            &[(PROCESS_MARKER, &longer)],
        ),
    ];
    server.crash();
    assert!(!is_running(codex));
    for other in &mut others {
        assert!(other.0.try_wait().unwrap().is_none());
        assert!(is_running(other.0.id()));
    }
}

/// Ends a process that this test started through its server.
fn end(pid: u32) {
    let pid = i32::try_from(pid)
        .ok()
        .and_then(rustix::process::Pid::from_raw);
    rustix::process::kill_process(pid.unwrap(), rustix::process::Signal::KILL).unwrap();
}

//! The server as `talia service` starts it (`--service`).

use std::io::{Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::Duration;

use rustix::process::{Pid, Signal, kill_process};

use crate::server::{Home, PATIENCE, command, path};

/// Runs a server with `arguments` until its log has `mark`, stops it in order
/// and gives what it wrote to its output, and the log.
async fn run_until(home: &Home, arguments: &[&str], mark: &str) -> (Output, String) {
    let mut command = command(home);
    command
        .env_remove("TALIA_TEST_SESSION")
        .arg("--service")
        .args(arguments)
        .stdout(Stdio::piped());
    let server = command.spawn().expect("the server starts");
    let log = home.state_dir().join("logs/talia.log");
    let read = || std::fs::read_to_string(&log).unwrap_or_default();
    let marked = async {
        while !read().contains(mark) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let marked = tokio::time::timeout(PATIENCE, marked).await;
    assert!(marked.is_ok(), "the log has no {mark:?}:\n{}", read());
    let pid = server.id().and_then(|pid| i32::try_from(pid).ok());
    let pid = pid.and_then(Pid::from_raw).expect("the server runs");
    kill_process(pid, Signal::TERM).expect("the signal is sent");
    let output = tokio::time::timeout(PATIENCE, server.wait_with_output()).await;
    let output = output.expect("the server stops").expect("its output");
    (output, read())
}

/// The output of a service goes to the system's journal.
#[tokio::test]
async fn a_service_prints_no_way_in() {
    let home = Home::new();
    let (output, log) = run_until(&home, &[], "ready on http://127.0.0.1:").await;
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    assert!(!log.contains("token="), "{log}");
}

/// Its network can come later than the server when the machine starts.
#[tokio::test]
async fn a_service_waits_for_its_address() {
    // The first is reserved for documentation: no machine has it. The other is
    // a name that nobody knows.
    for host in ["192.0.2.1", "no-such-name.invalid"] {
        let home = Home::new();
        let argument = format!("--host={host}");
        let mark = format!("waiting for the address {host}:");
        let (output, log) = run_until(&home, &[&argument], &mark).await;
        assert_eq!(output.status.code(), Some(0), "{log}");
    }
}

/// The part of systemd that an install asks for.
const SYSTEMCTL: &str = r#"#!/bin/sh
here=$(dirname "$0")
case "$2 $3" in
  "show --property=UnitPath") echo "UnitPath=$here/systemd/user.control $here/systemd/user" ;;
  "show talia.service")
    if [ -e "$here/pid" ]; then
      echo "ActiveState=active"; echo "MainPID=$(cat "$here/pid")"
    else
      echo "ActiveState=inactive"
    fi ;;
  "restart talia.service")
    sh -c "echo \$\$ > '$here/pid'; exec $(sed -n 's/^ExecStart=//p' "$here/systemd/user/talia.service")" \
      > "$here/output" 2>&1 < /dev/null &
    while [ ! -s "$here/pid" ]; do sleep 0.05; done ;;
  "stop talia.service") kill "$(cat "$here/pid")"; rm "$here/pid" ;;
esac
"#;

/// Ends a server that the script started and a test left.
pub struct Started(std::path::PathBuf);

/// Puts a systemd that is a script into `bin`, and an installed talia into the
/// home `user`.
pub fn stand_in(bin: &Path, user: &Path) -> Started {
    let app = user.join(".local/share/talia-app");
    for folder in [&app, bin] {
        std::fs::create_dir_all(folder).expect("a folder");
    }
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_talia"), app.join("talia")).expect("a link");
    let linger = "#!/bin/sh\necho Linger=yes\n";
    for (name, script) in [("systemctl", SYSTEMCTL), ("loginctl", linger)] {
        let program = bin.join(name);
        std::fs::write(&program, script).expect("a script");
        let runs = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(&program, runs).expect("it runs");
    }
    Started(bin.join("pid"))
}

impl Drop for Started {
    fn drop(&mut self) {
        let pid = std::fs::read_to_string(&self.0).unwrap_or_default();
        if let Some(pid) = pid.trim().parse().ok().and_then(Pid::from_raw) {
            let _ = kill_process(pid, Signal::KILL);
        }
    }
}

/// What `talia service install` says to run for a way in gives one, from the
/// server of the service.
#[tokio::test]
#[cfg(target_os = "linux")]
async fn the_command_that_an_install_names_gives_a_way_in() {
    let home = Home::new();
    let user = home.path().join("home");
    let bin = home.path().join("bin");
    let _started = stand_in(&bin, &user);
    let talia = user.join(".local/share/talia-app/talia");
    let shell = |line: &str| {
        let output = Command::new("/bin/sh")
            .args(["-c", line])
            .current_dir(home.path())
            .env_clear()
            .env("PATH", format!("{}:{}", bin.display(), path()))
            .env("HOME", &user)
            .env("TALIA_MODEL_MANIFEST_URL", "")
            .env(talia_agent_scope::SWITCH, "")
            .output();
        let output = output.expect("a shell");
        let said = String::from_utf8_lossy(&output.stdout).into_owned();
        let errors = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{line}: {said}{errors}");
        said
    };
    let free = TcpListener::bind("127.0.0.1:0").and_then(|free| free.local_addr());
    let address = free.expect("a port");
    let service = format!("{} service", talia.display());
    let base = home.base_dir();
    let said = shell(&format!(
        "{service} install --port {} --base-dir {}",
        address.port(),
        base.display()
    ));
    assert!(said.contains("runs as a service now"), "{said}");
    let named = said
        .lines()
        .find_map(|line| line.strip_prefix("Sign in a browser:"));
    let paired = shell(named.unwrap_or_else(|| panic!("no command in {said}")));
    let url = paired
        .lines()
        .find_map(|line| line.strip_prefix("Pairing URL: "));
    let url = url.unwrap_or_else(|| panic!("no link in {paired}"));
    let code = url
        .strip_prefix(&format!("http://{address}/pair#token="))
        .unwrap_or_else(|| panic!("{url} is of another server"));

    let body = format!(r#"{{"credential":"{code}"}}"#);
    let mut socket = TcpStream::connect(address).expect("the server listens");
    write!(
        socket,
        "POST /api/auth/browser-session HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .expect("it reads");
    let mut answer = String::new();
    socket.read_to_string(&mut answer).expect("an answer");
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    shell(&format!("{service} stop"));
    let output = std::fs::read_to_string(bin.join("output")).expect("its output");
    assert_eq!(output, "", "the journal is for others too");
}

/// launchd reads no such file, so on a Mac the server does it. Here because only
/// Linux shows the environment of a process.
#[tokio::test]
#[cfg(target_os = "linux")]
async fn a_server_that_launchd_started_reads_its_variables() {
    let home = Home::new();
    std::fs::create_dir_all(home.base_dir()).expect("a folder");
    let file = home.base_dir().join("service.env");
    std::fs::write(file, "MY_TOKEN='a b' \nPATH=/of/the/file\n").expect("a file");
    let mut command = command(&home);
    command
        .arg("--service")
        .env("XPC_SERVICE_NAME", talia_service::LABEL);
    let mut child = command.spawn().expect("it starts");
    let pid = child.id().expect("it runs");
    let ready = home.state_dir().join("server-runtime.json");
    let is_ready = async {
        while !ready.exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(PATIENCE, is_ready)
        .await
        .expect("it is ready");
    let environ = std::fs::read(format!("/proc/{pid}/environ")).expect("it still runs");
    let environ = String::from_utf8_lossy(&environ);
    let has = |start: &str| environ.split('\0').any(|entry| entry.starts_with(start));
    child.start_kill().expect("it ends");
    child.wait().await.expect("it ended");
    assert!(has("MY_TOKEN=a b"), "{environ}");
    // The login shell's folders come to it.
    assert!(environ.contains("/of/the/file"), "{environ}");
}

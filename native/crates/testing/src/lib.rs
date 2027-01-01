//! A real talia server in a temporary home, with the repository's scripted `claude`. The programs
//! are built by the server's own workspace: `scripts/server-programs`.
#![expect(
    clippy::missing_panics_doc,
    reason = "a test fails here with what the server said"
)]

mod devices;
pub mod over_ssh;

use std::ffi::OsString;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::{Value, json};
use talia_native_client::pairing::Pairing;
use talia_native_client::rpc::{Conversation, Message, socket_url};
use talia_native_client::store::Store;
use talia_native_client::{Session, http};
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::TcpStream;
use tokio::process::{Child, Command};
use tokio_tungstenite::tungstenite::Message as Frame;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;

/// Nothing in a test takes this long; one that waits longer has failed.
pub const PATIENCE: Duration = Duration::from_secs(30);

/// How long a server may take to print its way in. Where many tests share a disk one was still
/// opening new data after [`PATIENCE`]; one that waits longer than this hangs.
const START_PATIENCE: Duration = Duration::from_secs(120);

pub const PROJECT: &str = "project-test";

/// A home folder and what is in it. Removed when dropped.
pub struct Home(TempDir);

impl Default for Home {
    fn default() -> Self {
        Self::new()
    }
}

impl Home {
    #[must_use]
    pub fn new() -> Self {
        let home = Self(tempfile::tempdir().expect("a temporary folder"));
        for name in ["home", "project", "base/userdata"] {
            std::fs::create_dir_all(home.path().join(name)).expect("a folder");
        }
        home.agent(&program("fake-claude"));
        home
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        self.0.path()
    }

    /// Has the agent write the answer to a prompt `stream A | B | C` in pieces (`claude.py`), one
    /// for each call of [`Home::release`], and run a workflow of its own for the prompt
    /// `workflow of your own`.
    #[must_use]
    pub fn streaming(self) -> Self {
        let gate = self.path().join("gate");
        std::fs::create_dir_all(&gate).expect("a folder");
        let script = include_str!("claude.py")
            .replace("@FAKE@", &program("fake-claude").display().to_string())
            .replace("@GATE@", &gate.display().to_string());
        let path = self.path().join("claude.py");
        std::fs::write(&path, script).expect("the script");
        let run = std::os::unix::fs::PermissionsExt::from_mode(0o755);
        std::fs::set_permissions(&path, run).expect("a program");
        self.agent(&path);
        self
    }

    /// Has the agent offer `/compact`, and compact when it is sent.
    #[must_use]
    pub fn compacting(self) -> Self {
        let home = self.streaming();
        std::fs::write(home.path().join("gate/compacts"), "").expect("a file");
        home
    }

    /// Has every answer say that the agent read 250,000 tokens for it. After [`Home::streaming`].
    #[must_use]
    pub fn heavy(self) -> Self {
        std::fs::write(self.path().join("gate/heavy"), "").expect("a file");
        self
    }

    /// Starts the server with these `T3CODE_FEATURE_FLAGS`.
    #[must_use]
    pub fn feature_flags(self, flags: &str) -> Self {
        std::fs::write(self.path().join("feature-flags"), flags).expect("a file");
        self
    }

    /// Lets the streamed answer go on: the pieces are numbered from 1, and one past the last ends
    /// the turn.
    pub fn release(&self, number: usize) {
        let path = self.path().join("gate").join(number.to_string());
        std::fs::write(path, "").expect("a file");
    }

    /// Gives the server this computer's headless Chrome (Playwright's), so that it downloads none.
    /// `false` where there is none: a test then opens no page.
    #[must_use]
    pub fn browser(&self) -> bool {
        let Some((platform, found)) = headless_shell() else {
            return false;
        };
        let source = include_str!("../../../../crates/talia-preview/src/chrome/mod.rs");
        let version = source.split_once("pub const VERSION: &str = \"");
        let version = version.and_then(|(_, rest)| rest.split_once('"'));
        let (version, _) = version.expect("the version the server looks for");
        let folder = self.path().join("base/tools/chrome-headless-shell");
        let folder = folder.join(platform);
        std::fs::create_dir_all(&folder).expect("a folder");
        // The whole folder: on macOS the shell looks for its data beside the path it was started
        // by, and dies where only the program is linked.
        let whole = found.parent().expect("the shell's folder");
        std::os::unix::fs::symlink(whole, folder.join(version)).expect("a link");
        true
    }

    fn agent(&self, binary: &Path) {
        let settings = json!({"providerInstances": {"claudeAgent": {
            "driver": "claudeAgent", "enabled": true,
            "config": {"binaryPath": binary.display().to_string()},
        }}});
        let path = self.path().join("base/userdata/settings.json");
        std::fs::write(path, talia_json::stringify(&settings)).expect("the settings");
    }
}

/// The newest of Playwright's, with Chrome for Testing's name for this computer.
fn headless_shell() -> Option<(&'static str, PathBuf)> {
    let (platform, system, cache) = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => ("linux64", "linux64", ".cache/ms-playwright"),
        ("linux", "aarch64") => ("linux-arm64", "linux", ".cache/ms-playwright"),
        ("macos", "aarch64") => ("mac-arm64", "mac-arm64", "Library/Caches/ms-playwright"),
        _ => return None,
    };
    let cache = PathBuf::from(std::env::var_os("HOME")?).join(cache);
    let found = std::fs::read_dir(cache).ok()?.filter_map(|entry| {
        let entry = entry.ok()?;
        let name = entry.file_name().into_string().ok()?;
        let revision = name.strip_prefix("chromium_headless_shell-")?;
        let revision: u32 = revision.parse().ok()?;
        let folder = entry.path().join(format!("chrome-headless-shell-{system}"));
        let binary = folder.join("chrome-headless-shell");
        binary.exists().then_some((revision, binary))
    });
    let (_, binary) = found.max()?;
    Some((platform, binary))
}

/// The server's program, for what starts it itself.
#[must_use]
pub fn server_program() -> PathBuf {
    hold_the_usual_port();
    program("talia")
}

/// Until the tests end nobody has the port that a server takes first when none was chosen, so that
/// each takes a free one of its own. Else the server of another test takes it while the one that had
/// it is replaced, and that one does not come back on it.
fn hold_the_usual_port() {
    static HELD: Mutex<Option<TcpListener>> = Mutex::new(None);
    let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
    if held.is_none() {
        // It fails while another program has it, which is as good.
        *held = TcpListener::bind(("127.0.0.1", 4773)).ok();
    }
}

/// What [`Home::feature_flags`] asked for.
fn flags(home: &Home) -> Option<(&'static str, String)> {
    let flags = std::fs::read_to_string(home.path().join("feature-flags")).ok()?;
    Some(("T3CODE_FEATURE_FLAGS", flags))
}

/// `TALIA_SERVER_PROGRAMS` names another folder than the debug build of this checkout.
fn program(name: &str) -> PathBuf {
    let folder = std::env::var_os("TALIA_SERVER_PROGRAMS").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../target/debug"),
        PathBuf::from,
    );
    let program = folder.join(name);
    assert!(
        program.exists(),
        "{} is missing: run native/scripts/server-programs",
        program.display()
    );
    program
}

/// The command-line tools of code hosts. A server that looks for code hosts starts each one it
/// finds, and some of them reach the network by themselves (`az` does).
const HOST_TOOLS: [&str; 8] = ["az", "cafe", "fj", "gh", "glab", "gt", "origin", "src"];

/// What the system's own folders hold that reaches a host, the user's keys or the user's screen
/// (a Mac's do).
const SYSTEM_TOOLS: [&str; 7] = [
    "curl",
    "open",
    "osascript",
    "security",
    "ssh",
    "xcrun",
    "xdg-open",
];

/// `PATH` for a server under test: the test's own programs in `<home>/bin` (a scripted `gh`), then
/// for each code host's tool and each of the system's that reaches out one that only fails, the
/// machine's `node` (workflows run on it, and it is often not in a system folder), then the system's
/// own folders. Not the machine's `PATH`: a server would start the agents and tools installed on it,
/// which reach the network.
///
/// # Panics
///
/// If the folder cannot be made.
#[must_use]
pub fn server_path(home: &Home) -> OsString {
    let absent = home.path().join("absent");
    std::fs::create_dir_all(&absent).expect("a folder");
    for tool in HOST_TOOLS.iter().chain(&SYSTEM_TOOLS) {
        devices::program(&absent.join(tool), "#!/bin/sh\nexit 127\n");
    }
    let machine = std::env::var_os("PATH").unwrap_or_default();
    let node = std::env::split_paths(&machine)
        .map(|folder| folder.join("node"))
        .find(|node| node.is_file());
    if let Some(node) = node {
        // Already there when the server is started again.
        match std::os::unix::fs::symlink(node, absent.join("node")) {
            Err(error) if error.kind() != std::io::ErrorKind::AlreadyExists => {
                panic!("the link to node: {error}")
            }
            _ => {}
        }
    }
    // The one program of a Mac's `/usr/sbin` that the server lists listening programs with: the rest
    // of that folder changes the machine.
    if cfg!(target_os = "macos") {
        match std::os::unix::fs::symlink("/usr/sbin/lsof", absent.join("lsof")) {
            Err(error) if error.kind() != std::io::ErrorKind::AlreadyExists => {
                panic!("the link to lsof: {error}")
            }
            _ => {}
        }
    }
    let folders = [
        home.path().join("bin"),
        absent,
        "/usr/bin".into(),
        "/bin".into(),
    ];
    std::env::join_paths(folders).expect("folders without a colon")
}

/// The scripted `tailscale` of `talia-tailscale`'s tests, in the folder that every server of `home`
/// finds programs in first. It is on the tailnet as `desktop.invalid`, which leads nowhere.
pub struct Tailscale(PathBuf);

impl Tailscale {
    #[must_use]
    pub fn new(home: &Home) -> Self {
        const STATUS: &str = r#"{"BackendState":"Running","Self":{"DNSName":"desktop.invalid.","CapMap":{"https":null}}}"#;
        let folder = home.path().join("bin");
        std::fs::create_dir_all(&folder).expect("a folder");
        let script = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../crates/talia-tailscale/tests/it/fake-tailscale.sh");
        std::os::unix::fs::symlink(script, folder.join("tailscale")).expect("a link");
        let tailscale = Self(folder);
        tailscale.answers("status.json", STATUS);
        tailscale.answers("serve.json", "{}");
        tailscale
    }

    /// What it says from now on: `status.json` or `serve.json`.
    pub fn answers(&self, file: &str, text: &str) {
        std::fs::write(self.0.join(file), text).expect("written");
    }

    /// The route of this https port to what listens on `target`.
    pub fn leads(&self, port: u16, target: u16) {
        let route = format!(
            r#"{{"Web":{{"desktop.invalid:{port}":{{"Handlers":{{"/":{{"Proxy":"http://127.0.0.1:{target}"}}}}}}}}}}"#
        );
        self.answers("serve.json", &route);
    }

    /// Whether it was called with these words.
    #[must_use]
    pub fn was_told(&self, words: &str) -> bool {
        let calls = std::fs::read_to_string(self.0.join("calls")).unwrap_or_default();
        calls.lines().any(|call| call == words)
    }
}

/// What a server under test is started with, apart from what its test adds: none may reach a host
/// or this user's keys, whatever the machine has installed.
#[must_use]
pub fn server_environment(home: &Home) -> Vec<(OsString, OsString)> {
    let variables = [
        ("PATH", server_path(home)),
        ("HOME", home.path().join("home").into()),
        // A server reads the `PATH` of a login shell over its own, and a Mac's puts the system's
        // folders ahead of the test's.
        ("SHELL", test_shell(home.path()).into()),
        // Not the system's own file of git, which on a Mac hands out the Keychain's passwords.
        ("GIT_CONFIG_NOSYSTEM", "1".into()),
        // No `https` and no `git`; `ssh` is the one on `PATH`, the test's or one that fails.
        ("GIT_ALLOW_PROTOCOL", "file:ssh".into()),
        // Never the machine's own systemd.
        ("TALIA_AGENT_SCOPES", "".into()),
    ];
    variables.map(|(name, value)| (name.into(), value)).into()
}

/// A shell in `<folder>/shell`, by the user's shell's name: a reading of the login shell (`-ilc`)
/// gets the test's `.profile`, if it has one, and none of the machine's. A terminal gets the
/// user's shell without its start files: a Mac's put the system's folders ahead of the test's.
///
/// # Panics
///
/// If it cannot be written.
#[must_use]
pub fn test_shell(folder: &Path) -> PathBuf {
    let usual = if cfg!(target_os = "macos") {
        "/bin/zsh"
    } else {
        "/bin/bash"
    };
    let real = std::env::var_os("SHELL").map(PathBuf::from);
    let real = real.filter(|shell| {
        let name = shell.file_name().and_then(|name| name.to_str());
        matches!(name, Some("bash" | "dash" | "sh" | "zsh")) && shell.is_file()
    });
    let real = real.unwrap_or_else(|| usual.into());
    let made = folder.join("shell");
    std::fs::create_dir_all(&made).expect("a folder");
    let name = real.file_name().expect("a name");
    let shell = made.join(name);
    // Also before the arguments that ask for a login shell, which these overrule.
    let bare = match name.to_str() {
        Some("zsh") => "-f",
        Some("bash") => "--noprofile --norc",
        // `sh` reads its files only as a login shell, which no terminal of these asks it to be.
        _ => "",
    };
    // Already there when the server is started again, and may be running.
    if !shell.exists() {
        let script = format!(
            "#!/bin/sh\nif [ \"$1\" = -ilc ]; then\n  if [ -f \"$HOME/.profile\" ]; then . \"$HOME/.profile\"; fi\n  \
             exec /bin/sh -c \"$2\"\nfi\nexec '{}' {bare} \"$@\"\n",
            real.display()
        );
        devices::program(&shell, &script);
    }
    shell
}

pub struct Server {
    child: Child,
    pub origin: String,
    /// The printed way in, which works once.
    pub pairing_url: String,
}

impl Server {
    /// `port` 0 takes a free one.
    pub async fn start(home: &Home, port: u16) -> Self {
        Self::start_with(home, port, &[]).await
    }

    /// [`Server::start`] with variables of the test's own.
    pub async fn start_with(home: &Home, port: u16, variables: &[(&str, &str)]) -> Self {
        Self::start_program(&program("talia"), home, port, variables).await
    }

    /// [`Server::start`] as the release of that name. One that was only built names none.
    pub async fn start_release(home: &Home, port: u16, release: &str) -> Self {
        let folder = home.path().join("package");
        std::fs::create_dir_all(&folder).expect("a folder");
        std::fs::write(folder.join("VERSION"), format!("release {release}\n")).expect("a version");
        let (built, server) = (program("talia"), folder.join("talia"));
        // The one of an earlier start here is the built one itself: a copy over it would empty that.
        let _ = std::fs::remove_file(&server);
        if std::fs::hard_link(&built, &server).is_err() {
            std::fs::copy(&built, &server).expect("the server");
        }
        Self::start_program(&server, home, port, &[]).await
    }

    async fn start_program(
        program: &Path,
        home: &Home,
        port: u16,
        variables: &[(&str, &str)],
    ) -> Self {
        let errors = home.path().join("server.log");
        let log = std::fs::File::options()
            .create(true)
            .append(true)
            .open(&errors)
            .expect("a log");
        let mut child = Command::new(program)
            // Nothing of the shell: it may belong to an agent of a live server.
            .env_clear()
            .envs(server_environment(home))
            .envs(devices::environment(home))
            .envs(flags(home))
            // Test machines forbid the browser's sandbox.
            .env("T3CODE_SERVER_BROWSER_SANDBOX", "0")
            .envs(variables.iter().copied())
            .arg("serve")
            .arg(format!("--port={port}"))
            .arg("--base-dir")
            .arg(home.path().join("base"))
            .arg(home.path().join("project"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(log)
            .kill_on_drop(true)
            .spawn()
            .expect("the server starts");
        let mut lines = BufReader::new(child.stdout.take().expect("a pipe")).lines();
        let printed = async {
            while let Some(line) = lines.next_line().await.expect("text") {
                if let Some(url) = line.strip_prefix("Pairing URL: ") {
                    return Some(url.to_owned());
                }
            }
            None
        };
        let printed = tokio::time::timeout(START_PATIENCE, printed)
            .await
            .ok()
            .flatten();
        let Some(pairing_url) = printed else {
            let log = std::fs::read_to_string(errors).unwrap_or_default();
            panic!("the server did not get ready:\n{log}");
        };
        // Whatever it prints later must find a reader.
        tokio::spawn(async move { while let Ok(Some(_)) = lines.next_line().await {} });
        let origin = Pairing::parse(&pairing_url).expect("a pairing link").origin;
        Self {
            child,
            origin,
            pairing_url,
        }
    }

    #[must_use]
    pub fn port(&self) -> u16 {
        let port = self.origin.rsplit(':').next();
        port.and_then(|port| port.parse().ok()).expect("a port")
    }

    /// Stops it where it is, as a server that hangs: what it is sent waits, and nothing is
    /// answered until [`Server::go_on`] or it is killed.
    pub fn freeze(&self) {
        self.signal("-STOP");
    }

    pub fn go_on(&self) {
        self.signal("-CONT");
    }

    fn signal(&self, signal: &str) {
        let process = self.child.id().expect("it runs").to_string();
        let sent = std::process::Command::new("kill")
            .args([signal, &process])
            .status();
        assert!(sent.is_ok_and(|status| status.success()), "kill {signal}");
    }

    /// Returns when it has ended, whoever ended it.
    pub async fn ended(&mut self) {
        self.child.wait().await.expect("it ran");
    }

    /// Without a chance to put anything in order.
    pub async fn kill(mut self) {
        self.child.kill().await.expect("it ran");
    }

    /// Signs in with the printed link.
    pub async fn pair(&self) -> Session {
        let pairing = Pairing::parse(&self.pairing_url).expect("a pairing link");
        http::pair(&pairing).await.expect("a session")
    }

    /// A sign-in as `talia auth session issue` gives one, with the name that the app gives itself:
    /// all standard scopes, and not paired.
    pub async fn issued(&self, home: &Home) -> Session {
        let mut command = Command::new(program("talia"));
        command
            .env_clear()
            .envs(server_environment(home))
            .args(["auth", "session", "issue", "--token-only"])
            .args(["--label", "talia desktop", "--base-dir"])
            .arg(home.path().join("base"));
        let said = command.output().await.expect("it runs");
        assert!(said.status.success(), "{said:?}");
        let token = String::from_utf8(said.stdout).expect("text");
        let there = http::environment(&self.origin).await.expect("a server");
        Session {
            origin: self.origin.clone(),
            environment_id: there.environment_id,
            label: there.label,
            token: token.trim().into(),
        }
    }

    /// A link as `talia pair` prints it, under its own name or under `label`.
    pub async fn pair_command(&self, home: &Home, label: Option<&str>) -> Pairing {
        let mut command = Command::new(program("talia"));
        command
            .env_clear()
            .envs(server_environment(home))
            .args(["pair", "--base-dir"])
            .arg(home.path().join("base"));
        if let Some(label) = label {
            command.args(["--label", label]);
        }
        let said = command.output().await.expect("it runs");
        assert!(said.status.success(), "{said:?}");
        let said = String::from_utf8(said.stdout).expect("text");
        let link = said
            .lines()
            .find_map(|line| line.strip_prefix("Pairing URL: "));
        Pairing::parse(link.expect("a link")).expect("a pairing link")
    }

    /// Another way in, after the printed one is used.
    pub async fn new_pairing_url(&self, session: &Session) -> String {
        let host = self.origin.strip_prefix("http://").expect("an origin");
        let request = format!(
            "POST /api/auth/pairing-token HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\
             Authorization: Bearer {}\r\nContent-Type: application/json\r\n\
             Content-Length: 2\r\n\r\n{{}}",
            token_of(session)
        );
        let mut socket = TcpStream::connect(host).await.expect("the server listens");
        let sent = socket.write_all(request.as_bytes()).await;
        sent.expect("it reads");
        let mut answer = String::new();
        let read = socket.read_to_string(&mut answer).await;
        read.expect("text");
        let (_, body) = answer.split_once("\r\n\r\n").expect("an answer");
        let body = talia_json::parse(body).expect("JSON");
        let code = body["credential"].as_str().expect("a code");
        format!("{}/pair#token={code}", self.origin)
    }

    pub async fn create_project(&self, home: &Home, session: &Session) {
        let project = json!({
            "type": "project.create", "commandId": "command-project",
            "projectId": PROJECT, "title": "Lighthouse",
            "workspaceRoot": home.path().join("project").display().to_string(),
        });
        call(session, "projects.mutate", &project).await;
    }

    /// An empty thread in the project.
    pub async fn create_thread(&self, session: &Session, id: &str, title: &str) {
        self.create_thread_in(session, id, title, "full-access")
            .await;
    }

    /// An empty thread whose agent has this much access (`runtimeMode`).
    pub async fn create_thread_in(&self, session: &Session, id: &str, title: &str, access: &str) {
        let thread = json!({
            "type": "thread.create", "createdBy": "user", "creationSource": "web",
            "commandId": format!("command-{id}"), "threadId": id, "projectId": PROJECT,
            "title": title,
            "modelSelection": {"instanceId": "claudeAgent", "model": "claude-opus-5-5"},
            "runtimeMode": access, "interactionMode": "default",
            "branch": null, "worktreePath": null,
        });
        call(session, "orchestration.dispatchCommand", &thread).await;
    }
}

/// The session's token, for a request a test writes itself. No code can read it from a session, so
/// it is read from the file a store writes.
///
/// # Panics
/// When the file cannot be written and read.
#[must_use]
pub fn token_of(session: &Session) -> String {
    let folder = tempfile::tempdir().expect("a folder");
    Store::new(folder.path()).save(session).expect("kept");
    let file = std::fs::read(folder.path().join("sessions.json")).expect("written");
    let file: Value = serde_json::from_slice(&file).expect("json");
    let token = file["sessions"][0]["token"].as_str().expect("a token");
    token.to_owned()
}

/// One call on a socket of its own.
///
/// # Panics
/// When the server refuses it.
pub async fn call(session: &Session, method: &str, payload: &Value) {
    ask(session, method, payload).await;
}

/// [`call`], with what the server answered.
///
/// # Panics
/// When the server refuses it.
pub async fn ask(session: &Session, method: &str, payload: &Value) -> Value {
    let mut request = socket_url(&session.origin)
        .into_client_request()
        .expect("a request");
    let bearer = format!("Bearer {}", token_of(session));
    let bearer = bearer.parse().expect("a header");
    request.headers_mut().insert("authorization", bearer);
    let opened = tokio_tungstenite::connect_async(request).await;
    let (mut socket, _) = opened.expect("a socket");
    let mut conversation = Conversation::new(None);
    let (id, text) = conversation.request(method, payload);
    socket.send(Frame::text(text)).await.expect("it reads");
    let answer = async {
        while let Some(Ok(frame)) = socket.next().await {
            let Frame::Text(text) = frame else { continue };
            let received = conversation.receive(&text).expect("a frame");
            match received.message {
                Some(Message::Exit(of, result)) if of == id => return result,
                Some(Message::Defect(reason)) => panic!("{method}: {reason}"),
                _ => {}
            }
        }
        panic!("{method}: the socket ended");
    };
    let answer = tokio::time::timeout(PATIENCE, answer).await;
    let result = answer.unwrap_or_else(|_| panic!("{method}: no answer"));
    let result = result.unwrap_or_else(|refusal| panic!("{method}: {refusal:?}"));
    result.map_or(Value::Null, |raw| {
        talia_json::parse(raw.get()).expect("JSON")
    })
}

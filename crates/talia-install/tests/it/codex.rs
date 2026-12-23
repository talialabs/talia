//! The server's own Codex, installed from a release server on this machine,
//! against what upstream does with the same packages
//! (`tests/upstream/codex.mjs`).

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};
use talia_codex::managed::Program;
use talia_install::codex::{self, Codex, release};
use talia_install::state::{InstallState, Phase};
use talia_kernel::AgentDownloads as _;
use talia_prims::{SystemRandom, clock::SystemClock, uuid::Uuids};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;
use tokio::sync::broadcast::Receiver;

use crate::install::Base;
use crate::releases::{Release, Releases};
use crate::service::installs_with;

const OLD: &str = "0.160.0";
const NEW: &str = "0.166.0";
const NEXT: &str = "0.170.0";
const TARGET: &str = "x86_64-unknown-linux-musl";

#[derive(Deserialize)]
struct Recorded {
    pins: HashMap<String, Value>,
    pinned: Value,
    cases: HashMap<String, Value>,
}

fn recorded() -> Recorded {
    serde_json::from_str(include_str!("../upstream/expected/codex.json")).unwrap()
}

fn fixture(name: &str) -> Vec<u8> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/codex");
    fs::read(folder.join(format!("{name}.tar.gz"))).unwrap()
}

fn sha256(bytes: &[u8]) -> String {
    use sha2::{Digest as _, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// How an answer goes out.
#[derive(Clone, Copy)]
enum Sends {
    Whole,
    /// Half of it, and then nothing more.
    Stalls,
    /// The connection closes without an answer.
    HangsUp,
    /// Half of it before the connection closes; the rest is there for whoever
    /// asks for it.
    BreaksOff,
}

type Answer = (Vec<u8>, Sends);

/// The path of a request, and the byte it wants the answer from.
type Asked = (String, Option<usize>);

/// What answers on this machine: an answer a path.
#[derive(Clone, Default)]
struct Served(Arc<Mutex<HashMap<String, Answer>>>);

struct Server {
    base: String,
    served: Served,
    asked: Arc<Mutex<Vec<Asked>>>,
    listens: tokio::task::JoinHandle<()>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.listens.abort();
    }
}

impl Server {
    async fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        let served = Served::default();
        let answers = served.clone();
        let asked = Arc::<Mutex<Vec<Asked>>>::default();
        let asks = Arc::clone(&asked);
        let listens = tokio::spawn(async move {
            // Kept, so that a stalled answer stays open until the server goes.
            let mut open = tokio::task::JoinSet::new();
            while let Ok((mut client, _)) = listener.accept().await {
                let (answers, asks) = (answers.clone(), Arc::clone(&asks));
                open.spawn(async move {
                    let mut request = Vec::new();
                    let mut chunk = [0; 1024];
                    while !request.windows(4).any(|it| it == b"\r\n\r\n") {
                        match client.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(read) => request.extend_from_slice(&chunk[..read]),
                        }
                    }
                    let request = String::from_utf8_lossy(&request);
                    let path = request.split(' ').nth(1).unwrap_or_default().to_owned();
                    let from = request.lines().find_map(|line| {
                        let range = line.strip_prefix("range: bytes=")?;
                        range.strip_suffix('-')?.parse::<usize>().ok()
                    });
                    asks.lock().unwrap().push((path.clone(), from));
                    let found = answers.0.lock().unwrap().get(&path).cloned();
                    let (mut body, sends) = found.map_or_else(
                        || (b"not here".to_vec(), None),
                        |(body, sends)| (body, Some(sends)),
                    );
                    let mut status = match sends {
                        Some(Sends::HangsUp) => return,
                        Some(_) => "200 OK".to_owned(),
                        None => "404 Not Found".to_owned(),
                    };
                    if let (Some(Sends::BreaksOff), Some(from)) = (sends, from) {
                        let (last, all) = (body.len() - 1, body.len());
                        status = format!(
                            "206 Partial Content\r\ncontent-range: bytes {from}-{last}/{all}"
                        );
                        body.drain(..from);
                    }
                    let head = format!(
                        "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                        body.len()
                    );
                    let halved = match sends {
                        Some(Sends::Stalls) => true,
                        Some(Sends::BreaksOff) => from.is_none(),
                        _ => false,
                    };
                    let sent = if halved { body.len() / 2 } else { body.len() };
                    let _ = client.write_all(head.as_bytes()).await;
                    let _ = client.write_all(&body[..sent]).await;
                    if matches!(sends, Some(Sends::Stalls)) {
                        std::future::pending::<()>().await;
                    }
                    let _ = client.shutdown().await;
                });
            }
        });
        Self {
            base,
            served,
            asked,
            listens,
        }
    }

    fn serve(&self, path: &str, body: Vec<u8>) {
        let mut served = self.served.0.lock().unwrap();
        served.insert(path.to_owned(), (body, Sends::Whole));
    }

    /// Answers `path` differently from now on.
    fn sends(&self, path: &str, sends: Sends) {
        self.served.0.lock().unwrap().get_mut(path).unwrap().1 = sends;
    }

    fn asked(&self) -> Vec<Asked> {
        self.asked.lock().unwrap().clone()
    }

    fn package(&self, version: &str, body: Vec<u8>) {
        self.serve(&package_at(version), body);
    }
}

/// Where the release server has the package of `version`.
fn package_at(version: &str) -> String {
    format!("/releases/rust-v{version}/codex-package-{TARGET}.tar.gz")
}

/// One server's installation in a base folder of its own.
struct Home {
    base: tempfile::TempDir,
    server: Server,
    pin: release::LocalPin,
    path: Option<PathBuf>,
}

impl Home {
    /// With the package `name` pinned as version `NEW`.
    async fn new(name: &str) -> Self {
        let server = Server::new().await;
        let archive = fixture(name);
        let pin = release::LocalPin {
            version: NEW.to_owned(),
            sha256: sha256(&archive),
            bytes: archive.len() as u64,
        };
        server.package(NEW, archive);
        Self {
            base: tempfile::tempdir().unwrap(),
            server,
            pin,
            path: None,
        }
    }

    fn managed(&self) -> PathBuf {
        codex::directory(self.base.path())
    }

    /// A `codex` of the user's on the server's `PATH`.
    fn local(&mut self, script: &str) {
        use std::os::unix::fs::PermissionsExt as _;
        let bin = self.base.path().join("bin");
        fs::create_dir(&bin).unwrap();
        fs::write(bin.join("codex"), script).unwrap();
        fs::set_permissions(bin.join("codex"), fs::Permissions::from_mode(0o755)).unwrap();
        self.path = Some(bin);
    }

    /// A release as an earlier run of upstream left it.
    fn seed(&self, name: &str, version: &str, active: bool, sha: Option<&str>) {
        use std::os::unix::fs::PermissionsExt as _;
        let directory = self.managed().join(version);
        fs::create_dir_all(&directory).unwrap();
        let unpacked = std::process::Command::new("tar")
            .arg("-xzf")
            .arg(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join(format!("tests/fixtures/codex/{name}.tar.gz")),
            )
            .arg("-C")
            .arg(&directory)
            .status()
            .unwrap();
        assert!(unpacked.success());
        let record = json!({
            "version": version,
            "target": TARGET,
            "sha256": sha.map_or_else(|| sha256(&fixture(name)), str::to_owned),
        });
        let file = directory.join(".install-complete.json");
        fs::write(&file, record.to_string()).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        if active {
            let file = self.managed().join("active.json");
            fs::write(&file, json!({ "version": version }).to_string()).unwrap();
            fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        }
    }

    fn server(&self) -> Arc<Codex> {
        let clock = Arc::new(SystemClock::new());
        let uuids = Arc::new(Uuids::new(Arc::new(SystemRandom), clock.clone()));
        let path = self.path.as_ref().map(|it| it.display().to_string());
        let env = [("PATH".into(), path.unwrap_or_default().into())];
        let source = release::Source::local(&self.server.base, "linux", "x64", self.pin.clone());
        Codex::new(codex::Setup {
            managed: self.managed(),
            source: source.unwrap(),
            env: env.into_iter().collect(),
            clock,
            uuids,
            update_checks: Box::new(|| true),
        })
    }

    fn scrub(&self, value: &Value) -> Value {
        let base = self.base.path().display().to_string();
        let text = value.to_string().replace(&base, "<base>");
        serde_json::from_str(&text).unwrap()
    }

    fn state(&self, state: &InstallState) -> Value {
        let mut value = serde_json::to_value(state).unwrap();
        if state.operation_id.is_some() {
            value["operationId"] = json!("<op>");
        }
        self.scrub(&value)
    }

    /// Every file below the managed folder, with what is in the records.
    fn tree(&self) -> Value {
        use std::os::unix::fs::PermissionsExt as _;
        fn walk(root: &Path, at: &str, out: &mut Vec<Value>) {
            let mut names: Vec<String> = fs::read_dir(root.join(at))
                .unwrap()
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            for name in names {
                let path = if at.is_empty() {
                    name.clone()
                } else {
                    format!("{at}/{name}")
                };
                let info = fs::symlink_metadata(root.join(&path)).unwrap();
                if info.is_dir() {
                    out.push(json!({"path": path, "kind": "folder"}));
                    walk(root, &path, out);
                    continue;
                }
                let kind = if info.is_symlink() { "link" } else { "file" };
                let mut entry = json!({"path": path, "kind": kind});
                if name == "active.json" || name == ".install-complete.json" {
                    entry["text"] = fs::read_to_string(root.join(&path)).unwrap().into();
                    let mode = info.permissions().mode() & 0o777;
                    entry["mode"] = format!("{mode:o}").into();
                }
                out.push(entry);
            }
        }
        let mut out = Vec::new();
        if self.managed().exists() {
            walk(&self.managed(), "", &mut out);
        }
        self.scrub(&Value::Array(out))
    }
}

fn running(state: &InstallState) -> bool {
    state.is_running()
}

/// The phases of the operation that starts now, and how it ends. `before` is
/// the operation that was there.
async fn follow(
    codex: &Codex,
    mut changes: Receiver<InstallState>,
    before: Option<&str>,
) -> (Vec<String>, InstallState) {
    let mut phases: Vec<String> = Vec::new();
    loop {
        let state = tokio::time::timeout(Duration::from_secs(60), changes.recv());
        let state = state.await.expect("no end").unwrap();
        if state.operation_id.is_none() || state.operation_id.as_deref() == before {
            continue;
        }
        let phase = format!("{:?}", state.phase).to_lowercase();
        let said = format!("{phase}: {}", state.message.as_deref().unwrap_or("null"));
        if phases.last() != Some(&said) {
            phases.push(said);
        }
        if !running(&state) {
            // Told before the staging folder is gone: the tree is looked at.
            codex.close().await;
            return (phases, codex.state());
        }
    }
}

async fn install(codex: &Arc<Codex>) -> (Vec<String>, InstallState) {
    let before = codex.state().operation_id;
    let (_, changes) = codex.watch();
    codex.start().await.unwrap();
    follow(codex, changes, before.as_deref()).await
}

/// Compares what upstream recorded of an operation and the folder with ours.
fn check(home: &Home, name: &str, ran: &(Vec<String>, InstallState)) {
    let case = &recorded().cases[name];
    assert_eq!(json!(ran.0), case["phases"], "{name}");
    assert_eq!(home.state(&ran.1), case["ended"], "{name}");
    assert_eq!(home.tree(), case["tree"], "{name}");
}

async fn loaded(home: &Home) -> Arc<Codex> {
    let codex = home.server();
    codex.load().await;
    codex
}

#[test]
fn the_pinned_releases_are_upstreams() {
    let recorded = recorded().pinned;
    for (key, platform, arch) in [
        ("darwin-arm64", "darwin", "arm64"),
        ("darwin-x64", "darwin", "x64"),
        ("linux-arm64", "linux", "arm64"),
        ("linux-x64", "linux", "x64"),
    ] {
        let ours = release::pinned(platform, arch).unwrap();
        let theirs = &recorded[key];
        assert_eq!(ours.version, theirs["version"], "{key}");
        assert_eq!(ours.target, theirs["target"], "{key}");
        assert_eq!(ours.url, theirs["url"], "{key}");
        assert_eq!(ours.sha256, theirs["sha256"], "{key}");
        assert_eq!(json!(ours.bytes), theirs["archiveBytes"], "{key}");
    }
    assert_eq!(release::pinned("win32", "x64"), None);
}

#[tokio::test]
async fn a_release_is_installed_as_upstream_installs_it() {
    let home = Home::new("new").await;
    let codex = loaded(&home).await;
    let before = home.state(&codex.state());
    assert_eq!(before["phase"], "idle");
    let (_, changes) = codex.watch();
    let started = codex.start().await.unwrap();
    assert_eq!(home.state(&started), recorded().cases["fresh"]["started"]);
    check(&home, "fresh", &follow(&codex, changes, None).await);
}

#[tokio::test]
async fn what_upstream_refuses_is_refused() {
    // The packages here are the ones upstream was given.
    for (name, pin) in recorded().pins {
        assert_eq!(pin["sha256"], sha256(&fixture(&name)), "{name}");
        assert_eq!(pin["bytes"], fixture(&name).len(), "{name}");
    }
    for name in [
        "link",
        "hard-link",
        "dot",
        "no-host",
        "empty-host",
        "plain-rg",
        "other-version",
        "other-layout",
        "says-other",
        "ends-badly",
        "no-archive",
        "leads-up",
        "absolute",
        "empty-part",
        "backslash",
    ] {
        let home = Home::new(name).await;
        let codex = loaded(&home).await;
        check(&home, name, &install(&codex).await);
    }
    type Change = fn(&mut Home);
    let cases: [(&str, Change); 4] = [
        ("wrong-sha", |home| home.pin.sha256 = "0".repeat(64)),
        ("too-large", |home| home.pin.bytes = 10),
        ("too-small", |home| home.pin.bytes = 1_000_000),
        ("not-found", |home| {
            home.server.served.0.lock().unwrap().clear();
        }),
    ];
    for (name, change) in cases {
        let mut home = Home::new("new").await;
        change(&mut home);
        let codex = loaded(&home).await;
        check(&home, name, &install(&codex).await);
    }
}

#[tokio::test]
async fn an_installed_release_is_checked_or_refused_as_upstream_does() {
    let home = Home::new("new").await;
    let codex = loaded(&home).await;
    install(&codex).await;
    check(&home, "again", &install(&codex).await);

    for (name, active, sha) in [
        ("there-but-different", false, Some("1".repeat(64))),
        ("there-already", false, None),
    ] {
        let home = Home::new("new").await;
        home.seed("new", NEW, active, sha.as_deref());
        let codex = loaded(&home).await;
        check(&home, name, &install(&codex).await);
    }
}

#[tokio::test]
async fn a_release_is_removed_only_when_nothing_uses_it() {
    let home = Home::new("new").await;
    let codex = loaded(&home).await;
    install(&codex).await;
    let managed = home.managed();
    let case = &recorded().cases["removed"];
    let program = managed.join(NEW).join("bin/codex");
    let refused = codex.remove(vec![program.clone()]).await.unwrap_err();
    assert_eq!(
        json!({"operation": refused.operation, "detail": refused.detail}),
        case["inside"]
    );
    let leased = codex.lease().await.unwrap();
    assert_eq!(
        (leased.path.as_path(), leased.version.as_str()),
        (program.as_path(), NEW)
    );
    let refused = codex.remove(Vec::new()).await.unwrap_err();
    assert_eq!(
        json!({"operation": refused.operation, "detail": refused.detail}),
        case["leased"]["refused"]
    );
    assert!(program.is_file());
    drop(leased);
    // The folder itself is not inside it.
    let ended = codex.remove(vec![managed.clone(), "/bin/sh".into()]).await;
    assert_eq!(home.state(&ended.unwrap()), case["ended"]);
    assert!(!managed.exists());
    assert_eq!(codex.lease().await.map(|it| it.path), None);
}

#[tokio::test]
async fn an_older_release_is_updated_as_the_server_starts() {
    let home = Home::new("new").await;
    home.seed("old", OLD, true, None);
    let codex = home.server();
    let (_, changes) = codex.watch();
    codex.load().await;
    let ran = follow(&codex, changes, None).await;
    // The old release goes once the new one is active, unless a prune found the
    // gate taken; the next start finds it then.
    let codex = loaded(&home).await;
    drop(codex);
    check(&home, "older-than-the-pin", &ran);
}

#[tokio::test]
async fn what_is_on_disk_is_read_as_upstream_reads_it() {
    for name in ["newer-than-the-pin", "broken", "leftovers"] {
        let home = Home::new("new").await;
        match name {
            "newer-than-the-pin" => home.seed("next", NEXT, true, None),
            "broken" => {
                home.seed("new", NEW, true, None);
                fs::remove_file(home.managed().join(NEW).join("codex-path/rg")).unwrap();
            }
            _ => {
                home.seed("new", NEW, true, None);
                home.seed("old", OLD, false, None);
                let managed = home.managed();
                for name in [
                    ".install-long-ago",
                    ".active-long-ago",
                    ".install-now",
                    "kept",
                ] {
                    fs::create_dir(managed.join(name)).unwrap();
                    fs::write(managed.join(name).join("file"), "x").unwrap();
                }
                for name in [".install-long-ago", ".active-long-ago", "kept"] {
                    let old = std::time::UNIX_EPOCH + Duration::from_secs(1000);
                    let folder = fs::File::open(managed.join(name)).unwrap();
                    folder.set_modified(old).unwrap();
                }
            }
        }
        let codex = loaded(&home).await;
        let case = &recorded().cases[name];
        assert_eq!(home.state(&codex.state()), case["loaded"], "{name}");
        assert_eq!(home.tree(), case["tree"], "{name}");
        let resolves = codex.lease().await.is_some();
        assert_eq!(resolves, case.get("resolved").is_none(), "{name}");
    }
}

fn checksums() -> Vec<u8> {
    format!(
        "{}  other.tar.gz\n{}  codex-package-{TARGET}.tar.gz\n",
        "2".repeat(64),
        sha256(&fixture("next"))
    )
    .into_bytes()
}

/// A release server that has a release after the pin.
async fn with_newer() -> Home {
    let home = Home::new("new").await;
    home.server.serve(
        "/latest",
        json!({ "version": NEXT }).to_string().into_bytes(),
    );
    home.server.serve(
        &format!("/releases/rust-v{NEXT}/codex-package_SHA256SUMS"),
        checksums(),
    );
    home.server.package(NEXT, fixture("next"));
    home
}

#[tokio::test]
async fn a_newer_release_is_offered_and_installed() {
    let home = with_newer().await;
    let codex = loaded(&home).await;
    install(&codex).await;
    codex.check_for_update().await;
    let case = &recorded().cases["updated"];
    assert_eq!(home.state(&codex.state()), case["offered"]);
    check(&home, "updated", &install(&codex).await);

    let home = with_newer().await;
    let codex = loaded(&home).await;
    install(&codex).await;
    codex.check_for_update().await;
    let leased = codex.lease().await.unwrap();
    check(&home, "updated-while-leased", &install(&codex).await);
    // Both stay until what ran from the old one is gone.
    drop(leased);
    let codex = loaded(&home).await;
    assert!(!home.managed().join(NEW).exists());
    assert_eq!(codex.lease().await.unwrap().version, NEXT);
}

/// Who asks while the newest release is being looked up hears what is found:
/// the list of providers asks for every account at once.
#[tokio::test]
async fn a_second_look_for_a_release_waits_for_the_first() {
    let home = with_newer().await;
    let codex = loaded(&home).await;
    install(&codex).await;
    let second = async {
        codex.check_for_update().await;
        codex.state().version
    };
    let ((), second) = tokio::join!(codex.check_for_update(), second);
    assert_eq!(second.as_deref(), Some(NEXT));
}

/// The update of the provider's card, asked of a server that has not read its
/// disk yet: what the start tells of what it finds is not of the update, which
/// ends when the new release is in.
#[tokio::test]
async fn the_update_of_the_provider_card_ends_with_the_newer_release() {
    let home = with_newer().await;
    install(&loaded(&home).await).await;
    let codex = home.server();
    codex.check_for_update().await;
    let releases = Releases::serve(Release::new("1.6.1")).await;
    let installs = installs_with(&Base::new(), &releases, json!({}), Arc::clone(&codex));
    installs.install("codex", &|_| {}).await.unwrap();
    assert_eq!(codex.state().installed_version.as_deref(), Some(NEXT));
}

#[tokio::test]
async fn an_older_release_or_a_preview_is_not_offered() {
    for (name, version) in [
        ("older-on-npm", "0.100.0"),
        ("a-preview-on-npm", "0.170.0-alpha.1"),
    ] {
        let home = Home::new("new").await;
        let latest = json!({ "version": version }).to_string();
        home.server.serve("/latest", latest.into_bytes());
        let codex = loaded(&home).await;
        install(&codex).await;
        codex.check_for_update().await;
        let case = &recorded().cases[name];
        assert_eq!(home.state(&codex.state()), case["offered"], "{name}");
    }
}

#[tokio::test]
async fn a_codex_of_the_users_own_is_used_as_upstream_uses_it() {
    let scripts = [
        (
            "serves",
            format!("case \"$1\" in\n--version) echo 'codex-cli {NEW}';;\nesac"),
        ),
        (
            "old",
            "case \"$1\" in\n--version) echo 'codex-cli 0.100.0';;\nesac".to_owned(),
        ),
        (
            "preview",
            "case \"$1\" in\n--version) echo 'codex-cli 0.170.0-alpha.1';;\nesac".to_owned(),
        ),
        (
            "without-an-app-server",
            format!("case \"$1\" in\n--version) echo 'codex-cli {NEW}';;\n*) exit 1;;\nesac"),
        ),
    ];
    for (name, body) in scripts {
        let name = format!("local-{name}");
        let mut home = Home::new("new").await;
        home.local(&format!("#!/bin/sh\n{body}\n"));
        let codex = loaded(&home).await;
        let case = &recorded().cases[&name];
        assert_eq!(home.state(&codex.state()), case["loaded"], "{name}");
        let found = codex.lease().await;
        let resolved = found.map(|Program { path, version, .. }| {
            assert_eq!(path, home.base.path().join("bin/codex"), "{name}");
            json!({"source": "local", "version": version})
        });
        match resolved {
            Some(resolved) => assert_eq!(resolved, case["resolved"], "{name}"),
            None => assert!(case["resolved"].get("detail").is_some(), "{name}"),
        }
        assert_eq!(home.tree(), case["tree"], "{name}");
    }
}

#[tokio::test]
async fn a_cancelled_download_leaves_the_installed_release() {
    let home = with_newer().await;
    let codex = loaded(&home).await;
    install(&codex).await;
    codex.check_for_update().await;
    home.server.sends(&package_at(NEXT), Sends::Stalls);
    let started = codex.start().await.unwrap();
    assert_eq!(started.phase, Phase::Downloading);
    // A second start says what the first does.
    let again = codex.start().await.unwrap();
    assert_eq!(again.operation_id, started.operation_id);
    let refused = codex.remove(Vec::new()).await.unwrap_err();
    assert_eq!(refused.operation, "remove");
    let stale = codex.cancel("another").await.unwrap_err();
    assert_eq!(stale.operation, "cancel");
    let operation = started.operation_id.unwrap();
    let ended = codex.cancel(&operation).await.unwrap();
    assert_eq!(ended.phase, Phase::Cancelled);
    assert_eq!(
        ended.message.as_deref(),
        Some("Installation cancelled. The previous runtime is unchanged.")
    );
    assert_eq!(codex.lease().await.unwrap().version, NEW);
    let names: Vec<_> = fs::read_dir(home.managed())
        .unwrap()
        .map(|it| it.unwrap().file_name().into_string().unwrap())
        .filter(|it| it.starts_with('.'))
        .collect();
    assert_eq!(names, Vec::<String>::new());
}

/// Where nothing answers, the install fails at once, as upstream's does. What
/// has begun to arrive is taken up where it broke off, and checked whole.
#[tokio::test]
async fn a_download_fails_at_once_or_goes_on_where_it_broke_off() {
    let path = package_at(NEW);
    let home = Home::new("new").await;
    home.server.sends(&path, Sends::HangsUp);
    let codex = loaded(&home).await;
    let (_, ended) = install(&codex).await;
    assert_eq!(ended.phase, Phase::Failed);
    assert_eq!(home.server.asked(), [(path.clone(), None)]);

    let home = Home::new("new").await;
    home.server.sends(&path, Sends::BreaksOff);
    let codex = loaded(&home).await;
    check(&home, "fresh", &install(&codex).await);
    let half = fixture("new").len() / 2;
    assert_eq!(
        home.server.asked(),
        [(path.clone(), None), (path, Some(half))]
    );
}

/// An install that is asked for while the disk is still being read waits for
/// that: the release there may be newer than the pinned one.
#[tokio::test]
async fn nothing_is_installed_before_the_disk_is_read() {
    let mut home = Home::new("new").await;
    home.seed("next", NEXT, true, None);
    let base = home.base.path().to_owned();
    let (probing, go) = (base.join("probing"), base.join("go"));
    for pipe in [&probing, &go] {
        let made = std::process::Command::new("mkfifo").arg(pipe).status();
        assert!(made.unwrap().success());
    }
    // The first time, the user's `codex` says that it is asked, and waits.
    home.local(&format!(
        "#!/bin/sh\n[ -e '{base}/asked' ] && exit 1\n: > '{base}/asked'\necho > '{base}/probing'\nread line < '{base}/go'\nexit 1\n",
        base = base.display()
    ));
    let codex = home.server();
    let loads = Arc::clone(&codex);
    let loading = tokio::spawn(async move { loads.load().await });
    tokio::task::spawn_blocking(move || fs::read(probing))
        .await
        .unwrap()
        .unwrap();
    let (started, gone) = tokio::join!(
        codex.start(),
        tokio::task::spawn_blocking(move || fs::write(go, "\n"))
    );
    gone.unwrap().unwrap();
    loading.await.unwrap();
    assert_eq!(started.unwrap().phase, Phase::Verifying);
    codex.close().await;
    assert!(home.managed().join(NEXT).is_dir());
    assert!(!home.managed().join(NEW).exists());
    assert_eq!(home.server.asked(), []);
}

/// A crash in the middle of a removal leaves the folder under another name.
#[tokio::test]
async fn what_a_removal_left_behind_goes_at_the_next_start() {
    let home = Home::new("new").await;
    let tools = home.managed().parent().unwrap().to_owned();
    let ours = tools.join(".remove-codex-4e0c");
    let again = tools.join(".remove-.remove-codex-4e0c-9a1f");
    let others = tools.join(".remove-antigravity-77b2");
    for folder in [&ours, &again, &others] {
        fs::create_dir_all(folder.join(NEW)).unwrap();
        fs::write(folder.join(NEW).join("codex"), "x").unwrap();
    }
    loaded(&home).await;
    assert!(!ours.exists() && !again.exists());
    assert!(others.join(NEW).join("codex").is_file());
}

/// Nothing is removed through a link, whether the folder itself or a release
/// in it is one.
#[tokio::test]
async fn removing_follows_no_link() {
    let elsewhere = tempfile::tempdir().unwrap();
    let kept = elsewhere.path().join("0.1.0/kept");
    fs::create_dir_all(kept.parent().unwrap()).unwrap();
    fs::write(&kept, "mine").unwrap();

    // A release that is a link, beside the real one.
    let home = Home::new("new").await;
    home.seed("new", NEW, true, None);
    std::os::unix::fs::symlink(kept.parent().unwrap(), home.managed().join("0.1.0")).unwrap();
    loaded(&home).await;
    assert!(!home.managed().join("0.1.0").exists(), "the link is old");
    assert!(kept.is_file());

    // The folder itself a link: nothing in it is pruned, and only the link is
    // removed.
    let real = tempfile::tempdir().unwrap();
    let home = Home::new("new").await;
    fs::create_dir_all(home.managed().parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(real.path(), home.managed()).unwrap();
    home.seed("new", NEW, true, None);
    fs::create_dir(real.path().join("0.1.0")).unwrap();
    fs::write(real.path().join("0.1.0/kept"), "mine").unwrap();
    let codex = loaded(&home).await;
    assert!(real.path().join("0.1.0/kept").is_file());
    codex.remove(Vec::new()).await.unwrap();
    assert!(fs::symlink_metadata(home.managed()).is_err());
    assert!(real.path().join("0.1.0/kept").is_file());
    assert!(real.path().join(NEW).join("bin/codex").is_file());
}

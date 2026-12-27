//! `--tailscale-serve`: the server publishes itself when it is ready and takes
//! the route down on the way out. `talia pair --tailscale` publishes a running
//! server. The `tailscale` here is the scripted one of talia-tailscale's tests,
//! first on every `PATH`, and its name (`.invalid`) resolves nowhere.

use std::fs;
use std::net::TcpListener;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, Instant};

use tokio::io::{AsyncBufReadExt as _, BufReader};

use crate::commands;
use crate::server::{Home, PATIENCE, Server, command, path};
use crate::sign_in::{pair, start};

const STATUS: &str =
    r#"{"BackendState":"Running","Self":{"DNSName":"desktop.invalid.","CapMap":{"https":null}}}"#;

/// A folder with the scripted `tailscale` and what it answers.
struct Scripted(tempfile::TempDir);

impl Scripted {
    fn new() -> Self {
        let folder = tempfile::tempdir().expect("a folder");
        let script = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../talia-tailscale/tests/it/fake-tailscale.sh");
        symlink(script, folder.path().join("tailscale")).expect("a link");
        let scripted = Self(folder);
        scripted.write("status.json", STATUS);
        scripted.write("serve.json", "{}");
        scripted
    }

    fn write(&self, name: &str, text: &str) {
        fs::write(self.0.path().join(name), text).expect("written");
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.0.path().join(name)).unwrap_or_default()
    }

    /// A `PATH` on which it is the `tailscale` that is found.
    fn path(&self) -> String {
        format!("{}:{}", self.0.path().display(), path())
    }

    /// The calls that would have published something.
    fn published(&self) -> usize {
        let calls = self.read("calls");
        calls.lines().filter(|call| call.contains("--bg")).count()
    }

    /// `talia pair --tailscale <args>` on the data of `home`.
    fn pair(&self, home: &Home, args: &[&str]) -> tokio::process::Command {
        let base = home.base_dir().display().to_string();
        let mut all = vec!["pair", "--tailscale", "--base-dir", &base];
        all.extend(args);
        let mut command = commands::command(home, &home.project(), &all);
        command.env("PATH", self.path());
        command
    }
}

fn port_of(server: &Server) -> u16 {
    let port = server.origin.rsplit(':').next();
    port.and_then(|port| port.parse().ok()).expect("a port")
}

fn interrupt(child: &tokio::process::Child) {
    let id = child.id().expect("it runs").try_into().expect("a pid");
    let process = rustix::process::Pid::from_raw(id).expect("a process");
    rustix::process::kill_process(process, rustix::process::Signal::INT).expect("sent");
}

/// The route of the https port `port` to what listens on `target`.
fn route(port: u16, target: u16) -> String {
    format!(
        r#"{{"Web":{{"desktop.invalid:{port}":{{"Handlers":{{"/":{{"Proxy":"http://127.0.0.1:{target}"}}}}}}}}}}"#
    )
}

#[tokio::test]
async fn tailscale_serve_publishes_and_takes_down() {
    let home = Home::new();
    let tailscale = Scripted::new();
    let calls = || tailscale.read("calls");

    let mut command = command(&home);
    command
        .env_remove("TALIA_TEST_SESSION")
        .env("PATH", tailscale.path())
        .arg("--tailscale-serve")
        .stdout(Stdio::piped());
    let mut server = Server::spawn(command).await;
    let port = server.origin.rsplit(':').next().expect("a port").to_owned();

    // The way in waits for the start of Serve, and without an https address
    // that answers it names the local one.
    let mut lines = BufReader::new(server.take_stdout()).lines();
    let said = async {
        while let Some(line) = lines.next_line().await.expect("text") {
            if let Some(address) = line.strip_prefix("Connection string: ") {
                return address.to_owned();
            }
        }
        panic!("the server does not say how to get in");
    };
    let address = tokio::time::timeout(PATIENCE, said).await.expect("in time");
    assert_eq!(address, format!("http://127.0.0.1:{port}"));
    let published = format!("serve --bg --https=443 http://127.0.0.1:{port}\n");
    assert!(calls().contains(&published), "{}", calls());

    let published = route(443, port.parse().expect("a port"));
    tailscale.write("serve.json", &published);
    // The script's `serve --bg` succeeds when it has routes to leave behind.
    tailscale.write("after.json", &published);
    // `pair` knows that this server takes its route down again.
    let paired = tailscale
        .pair(&home, &[])
        .output()
        .await
        .expect("talia runs");
    let said = String::from_utf8_lossy(&paired.stdout).into_owned();
    let told = String::from_utf8_lossy(&paired.stderr);
    for part in [
        "which normally takes the route down when it stops",
        "remove it with `tailscale serve --https=443 --set-path=/ off`",
    ] {
        assert!(told.contains(part), "{part}: {said}{told}");
    }
    assert!(!told.contains("persists across restarts"), "{told}");
    server.signal(rustix::process::Signal::TERM);
    assert_eq!(server.exit_code().await, Some(0), "{}", server.log.text());
    let off = "serve --https=443 --set-path=/ off\n";
    assert!(calls().contains(off), "{}\n{}", calls(), server.log.text());
}

/// Killed, a server cannot take its route down: the next one does, where nothing
/// is to be published any more.
#[tokio::test]
async fn a_route_that_a_killed_server_left_goes_at_the_next_start() {
    let home = Home::new();
    let tailscale = Scripted::new();
    let calls = || tailscale.read("calls");
    let start = |serves: bool| {
        let mut command = command(&home);
        command.env("PATH", tailscale.path());
        command.env_remove("TALIA_TEST_SESSION");
        if serves {
            command.args(["--tailscale-serve", "--tailscale-serve-port", "8443"]);
        }
        command
    };
    let mut server = Server::spawn(start(true)).await;
    let port = port_of(&server);
    let published = format!("serve --bg --https=8443 http://127.0.0.1:{port}");
    until("publish", || calls().contains(&published)).await;
    tailscale.write("serve.json", &route(8443, port));

    // What the app asks before its switch, here of a server that is published.
    let base = home.base_dir().display().to_string();
    let words = [
        "service",
        "tailscale",
        "--port",
        "8443",
        "--base-dir",
        &base,
    ];
    let mut look = commands::command(&home, &home.project(), &words);
    let said = look.env("PATH", tailscale.path()).output().await;
    let said = said.expect("talia runs");
    let said = String::from_utf8_lossy(&said.stdout).into_owned();
    assert_eq!(said, "{\"address\":\"https://desktop.invalid:8443\"}\n");

    server.signal(rustix::process::Signal::KILL);
    server.exit_code().await;
    let off = "serve --https=8443 --set-path=/ off\n";
    assert!(!calls().contains(off));
    let server = Server::spawn(start(false)).await;
    until("end of the route", || calls().contains(off)).await;
    server.stop().await;
}

#[tokio::test]
async fn pair_gives_a_code_only_for_a_server_it_could_publish() {
    let home = Home::new();
    let tailscale = Scripted::new();
    let (server, _) = start(&home, "0").await;
    let port = port_of(&server);
    let links = "SELECT count(*) FROM auth_pairing_links";
    let made = commands::count(&home, links);
    let refused = async |args: &[&str], why: &str| {
        let ran = tailscale.pair(&home, args).output().await;
        let ran = ran.expect("talia runs");
        let said = String::from_utf8_lossy(&ran.stderr);
        assert_eq!(ran.status.code(), Some(1), "{why}: {said}");
        assert!(said.contains(why), "{why}: {said}");
        assert_eq!(
            commands::count(&home, links),
            made,
            "{why}: a link was made"
        );
    };

    refused(&["--tailscale-serve-port", "0"], "a port from 1 to 65535").await;
    let unnamed = r#"{"BackendState":"Running","Self":{"CapMap":{"https":null}}}"#;
    tailscale.write("status.json", unnamed);
    refused(&[], "no MagicDNS name").await;
    let plain = r#"{"BackendState":"Running","Self":{"DNSName":"desktop.invalid.","CapMap":{}}}"#;
    tailscale.write("status.json", plain);
    refused(&[], "not enabled on your tailnet").await;
    tailscale.write("status.json", STATUS);

    // Another app that runs keeps its route.
    let app = TcpListener::bind("127.0.0.1:0").expect("a port");
    let apps = app.local_addr().expect("an address").port();
    tailscale.write("serve.json", &route(443, apps));
    refused(&[], "already serves something").await;
    assert_eq!(tailscale.published(), 0, "{}", tailscale.read("calls"));

    tailscale.write("serve.json", "{}");
    tailscale.write("bg.stderr", "Access denied: serve config denied");
    let why = if cfg!(target_os = "linux") {
        "tailscale set --operator"
    } else {
        "tailscale serve failed"
    };
    refused(&[], why).await;
    fs::remove_file(tailscale.0.path().join("bg.stderr")).expect("removed");

    // The script's `serve --bg` succeeds when it has routes to leave behind.
    tailscale.write("after.json", &route(8443, port));
    let asked = ["--tailscale-serve-port", "8443"];
    let ran = tailscale.pair(&home, &asked).output().await;
    let ran = ran.expect("talia runs");
    let said = String::from_utf8_lossy(&ran.stdout).into_owned();
    let failed = String::from_utf8_lossy(&ran.stderr);
    assert_eq!(ran.status.code(), Some(0), "{said}{failed}");
    let publish = format!("serve --bg --https=8443 http://127.0.0.1:{port}");
    assert!(tailscale.read("calls").lines().any(|call| call == publish));
    let url = "Pairing URL: https://desktop.invalid:8443/pair#token=";
    for part in [url, "The HTTPS endpoint has not answered yet"] {
        assert!(said.contains(part), "{part}: {said}");
    }
    let note =
        "persists across restarts. Remove it with `tailscale serve --https=8443 --set-path=/ off`";
    assert!(failed.contains(note), "{failed}");
    let code = said.lines().find_map(|line| line.strip_prefix("Token: "));
    pair(&server, code.expect("a code")).await;
    server.stop().await;
}

/// Waits for another process, not for a time.
async fn until(what: &str, done: impl Fn() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < PATIENCE, "no {what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// A `tailscale serve` can wait for somebody to enable HTTPS, and would publish
/// whenever they do.
#[tokio::test]
async fn an_interrupted_pair_leaves_no_tailscale_behind() {
    let home = Home::new();
    let tailscale = Scripted::new();
    tailscale.write("bg.wrapper", "");
    let (server, _) = start(&home, "0").await;
    let mut command = tailscale.pair(&home, &[]);
    let child = command.spawn().expect("talia runs");
    let started = || tailscale.read("real.pid").ends_with('\n');
    until("call", started).await;
    interrupt(&child);
    let ran = tokio::time::timeout(PATIENCE, child.wait_with_output()).await;
    let ran = ran.expect("it ends").expect("an output");
    assert_eq!(ran.status.code(), Some(130));
    assert!(ran.stdout.is_empty(), "a code was printed");
    // Whether it took effect cannot be known: the person is told how to undo it.
    let told = String::from_utf8_lossy(&ran.stderr);
    let note = "may have been set; remove it with `tailscale serve --https=443 --set-path=/ off`";
    assert!(told.contains(note), "{told}");
    let real = tailscale.read("real.pid").trim().parse().expect("a pid");
    let real = rustix::process::Pid::from_raw(real).expect("a process");
    until("end of tailscale", || {
        rustix::process::test_kill_process(real).is_err()
    })
    .await;
    server.stop().await;
}

/// The https name of the scripted `tailscale` resolves nowhere, so `pair` asks
/// it for some seconds after publishing, and can be ended there.
#[tokio::test]
async fn a_pair_that_is_ended_after_publishing_has_named_the_route() {
    let home = Home::new();
    let tailscale = Scripted::new();
    let (server, _) = start(&home, "0").await;
    tailscale.write("after.json", &route(443, port_of(&server)));
    let mut child = tailscale.pair(&home, &[]).spawn().expect("talia runs");
    let mut lines = BufReader::new(child.stderr.take().expect("a pipe")).lines();
    let told = async {
        while let Some(line) = lines.next_line().await.expect("text") {
            if line.contains("Remove it with `tailscale serve --https=443 --set-path=/ off`") {
                return;
            }
        }
        panic!("the route is not named");
    };
    tokio::time::timeout(PATIENCE, told).await.expect("in time");
    interrupt(&child);
    let ran = tokio::time::timeout(PATIENCE, child.wait_with_output()).await;
    let ran = ran.expect("it ends").expect("an output");
    assert_eq!(ran.status.code(), Some(130));
    assert!(ran.stdout.is_empty(), "a code was printed");
    server.stop().await;
}

/// The https address says nothing either way, so the server is asked again.
#[tokio::test]
async fn a_server_that_stops_while_it_is_published_gets_no_code() {
    let home = Home::new();
    let tailscale = Scripted::new();
    let (server, _) = start(&home, "0").await;
    tailscale.write("after.json", &route(443, port_of(&server)));
    tailscale.write("bg.gate", "");
    let links = "SELECT count(*) FROM auth_pairing_links";
    let made = commands::count(&home, links);
    let child = tailscale.pair(&home, &[]).spawn().expect("talia runs");
    until("publish", || tailscale.published() == 1).await;
    server.stop().await;
    fs::remove_file(tailscale.0.path().join("bg.gate")).expect("removed");
    let ran = tokio::time::timeout(PATIENCE, child.wait_with_output()).await;
    let ran = ran.expect("it ends").expect("an output");
    let told = String::from_utf8_lossy(&ran.stderr);
    assert_eq!(ran.status.code(), Some(1), "{told}");
    assert!(told.contains("no longer answers"), "{told}");
    assert!(ran.stdout.is_empty(), "a code was printed");
    assert_eq!(commands::count(&home, links), made, "a link was made");
}

/// The data has a signing key from an earlier start with sign-in, so only the
/// record of the server says that this one has none.
#[tokio::test]
async fn a_server_with_a_test_session_is_not_published() {
    let home = Home::new();
    let tailscale = Scripted::new();
    let (server, _) = start(&home, "0").await;
    server.stop().await;
    let server = Server::spawn(command(&home)).await;
    let ran = tailscale.pair(&home, &[]).output().await;
    let ran = ran.expect("talia runs");
    let told = String::from_utf8_lossy(&ran.stderr);
    assert_eq!(ran.status.code(), Some(1), "{told}");
    assert!(told.contains("TALIA_TEST_SESSION"), "{told}");
    assert_eq!(tailscale.read("calls"), "", "tailscale was called");
    server.stop().await;
}

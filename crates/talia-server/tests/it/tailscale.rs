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
    let failed = String::from_utf8_lossy(&paired.stderr);
    let note = "takes the route down when it stops";
    assert!(said.contains(note), "{said}{failed}");
    assert!(!said.contains("persists across restarts"), "{said}");
    server.signal(rustix::process::Signal::TERM);
    assert_eq!(server.exit_code().await, Some(0), "{}", server.log.text());
    let off = "serve --https=443 --set-path=/ off\n";
    assert!(calls().contains(off), "{}\n{}", calls(), server.log.text());
}

#[tokio::test]
async fn pair_gives_a_code_only_for_a_server_it_could_publish() {
    let home = Home::new();
    let tailscale = Scripted::new();
    let (server, _) = start(&home, "0").await;
    let port: u16 = server
        .origin
        .rsplit(':')
        .next()
        .and_then(|port| port.parse().ok())
        .expect("a port");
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
    for part in [
        url,
        "persists across restarts. Remove it with `tailscale serve --https=8443 --set-path=/ off`",
        "The HTTPS endpoint has not answered yet",
    ] {
        assert!(said.contains(part), "{part}: {said}");
    }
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
    let pid = |id: i32| rustix::process::Pid::from_raw(id).expect("a process");
    let asking = pid(child.id().expect("it runs").try_into().expect("a pid"));
    rustix::process::kill_process(asking, rustix::process::Signal::INT).expect("sent");
    let ran = tokio::time::timeout(PATIENCE, child.wait_with_output()).await;
    let ran = ran.expect("it ends").expect("an output");
    assert_eq!(ran.status.code(), Some(130));
    assert!(ran.stdout.is_empty(), "a code was printed");
    let real = pid(tailscale.read("real.pid").trim().parse().expect("a pid"));
    until("end of tailscale", || {
        rustix::process::test_kill_process(real).is_err()
    })
    .await;
    server.stop().await;
}

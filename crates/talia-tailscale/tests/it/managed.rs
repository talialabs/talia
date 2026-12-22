//! `manageTailscaleServe` against the scripted program: the calls of the start
//! and of the way out are upstream's.

use std::fs;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::Value;
use talia_prims::ManualClock;
use talia_tailscale::Tailscale;
use talia_tailscale::serve::{Publication, manage};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use crate::rows;

/// The port the server is said to listen on, one with a live listener and one
/// with none.
struct Ports {
    ours: u16,
    live: u16,
    dead: u16,
    _listeners: [TcpListener; 2],
}

fn ports() -> Ports {
    let listen = || TcpListener::bind("127.0.0.1:0").expect("a port");
    let port = |listener: &TcpListener| listener.local_addr().expect("an address").port();
    let (ours, live, dead) = (listen(), listen(), listen());
    Ports {
        ours: port(&ours),
        live: port(&live),
        dead: port(&dead),
        _listeners: [ours, live],
    }
}

struct Machine {
    folder: tempfile::TempDir,
    program: PathBuf,
}

impl Machine {
    fn new(scenario: &Value, ports: &Ports) -> Self {
        let folder = tempfile::tempdir().expect("a folder");
        let program = folder.path().join("tailscale");
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/it/fake-tailscale.sh");
        std::os::unix::fs::symlink(script, &program).expect("a link");
        let fill = |text: &str| {
            text.replace("{PORT}", &ports.ours.to_string())
                .replace("{LIVE}", &ports.live.to_string())
                .replace("{DEAD}", &ports.dead.to_string())
        };
        let write = |name: &str, text: &str| {
            fs::write(folder.path().join(name), text).expect("written");
        };
        let status = r#"{"BackendState":"Running","Self":{"DNSName":"desktop.tail.ts.net.","CapMap":{"https":null}}}"#;
        write("status.json", scenario["status"].as_str().unwrap_or(status));
        write("serve.json", &fill(scenario["serve"].as_str().expect("routes")));
        if let Some(after) = scenario["after"].as_str() {
            write("after.json", &fill(after));
        }
        if let Some(complaint) = scenario["bg"].as_str() {
            write("bg.stderr", complaint);
        }
        if scenario["serveFails"].as_bool() == Some(true) {
            write("serve.fails", "");
        }
        Self { folder, program }
    }

    fn calls(&self, ports: &Ports) -> Vec<String> {
        let calls = fs::read_to_string(self.folder.path().join("calls")).unwrap_or_default();
        calls
            .lines()
            .map(|line| line.replace(&ports.ours.to_string(), "{PORT}"))
            .collect()
    }

    fn publication(&self, ports: &Ports) -> Publication {
        Publication {
            url_host: "127.0.0.1".to_owned(),
            local_port: ports.ours,
            serve_port: 8443,
        }
    }
}

fn list(value: &Value) -> Vec<String> {
    let words = value.as_array().expect("a list");
    words
        .iter()
        .map(|word| word.as_str().expect("text").to_owned())
        .collect()
}

#[tokio::test]
async fn the_calls_are_upstreams() {
    let ports = ports();
    for scenario in rows("managed") {
        let name = scenario["name"].as_str().expect("a name");
        let machine = Machine::new(scenario, &ports);
        let clock = ManualClock::default();
        let tailscale = Tailscale::with_program(machine.program.clone(), Arc::new(clock));
        let (published, up) = oneshot::channel();
        let stop = CancellationToken::new();
        let publication = machine.publication(&ports);
        let managed = tokio::spawn({
            let stop = stop.clone();
            async move { manage(&tailscale, publication, published, stop).await }
        });
        assert_eq!(up.await.expect("told"), scenario["published"] == true, "{name}");
        let started = machine.calls(&ports);
        assert_eq!(started, list(&scenario["started"]), "{name}");
        stop.cancel();
        managed.await.expect("ends");
        let mut stopped = machine.calls(&ports).split_off(started.len());
        stopped.sort();
        assert_eq!(stopped, list(&scenario["stopped"]), "{name}");
    }
}

/// Waits for another process; the clock of the code under test stands still.
async fn until(what: &str, done: impl Fn() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < Duration::from_secs(60), "no {what}");
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn a_port_that_is_left_by_the_other_is_taken() {
    let ports = ports();
    let live = TcpListener::bind("127.0.0.1:0").expect("a port");
    let other = live.local_addr().expect("an address").port();
    let held = format!(
        r#"{{"Web":{{"desktop.tail.ts.net:8443":{{"Handlers":{{"/":{{"Proxy":"http://127.0.0.1:{other}"}}}}}}}}}}"#
    );
    let mine = r#"{"Web":{"desktop.tail.ts.net:8443":{"Handlers":{"/":{"Proxy":"http://127.0.0.1:{PORT}"}}}}}"#;
    let scenario = serde_json::json!({ "serve": held, "after": mine });
    let machine = Machine::new(&scenario, &ports);
    let clock = ManualClock::default();
    let tailscale = Tailscale::with_program(machine.program.clone(), Arc::new(clock.clone()));
    let (published, up) = oneshot::channel();
    let stop = CancellationToken::new();
    let publication = machine.publication(&ports);
    let managed = tokio::spawn({
        let stop = stop.clone();
        async move { manage(&tailscale, publication, published, stop).await }
    });
    assert!(!up.await.expect("told"));
    let publishes = || {
        let calls = machine.calls(&ports);
        calls.iter().filter(|call| call.contains("--bg")).count()
    };
    // While the other listens, its route stays.
    until("wait for a repair", || clock.sleepers() == 1).await;
    clock.advance(Duration::from_secs(30)).await;
    until("second look", || machine.calls(&ports).len() == 2).await;
    until("wait for a repair", || clock.sleepers() == 1).await;
    assert_eq!(publishes(), 0);
    drop(live);
    clock.advance(Duration::from_secs(30)).await;
    until("repair", || publishes() == 1).await;
    stop.cancel();
    managed.await.expect("ends");
    let calls = machine.calls(&ports);
    let last = "serve --https=8443 --set-path=/ off".to_owned();
    assert!(calls.contains(&last), "{calls:?}");
}

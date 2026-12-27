//! What a running server does when it looks again: what cannot be told is not
//! taken for gone, and a route of ours does not stay on Funnel, however it came
//! there.

use std::fs;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use talia_prims::ManualClock;
use talia_tailscale::serve::{Publication, manage};
use talia_tailscale::{Tailscale, clear};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::managed::{Counting, Machine, Ports, ports, route_to, until};

const OFF: &str = "serve --https=8443 --set-path=/ off";
const RUNNING: &str = r#"{"BackendState":"Running","Self":{"DNSName":"desktop.tail.ts.net.","CapMap":{"https":null}}}"#;
/// What `tailscale status --json` says until tailscaled has its network map.
const EARLY: [&str; 2] = [r#"{"BackendState":"NoState","Self":{}}"#, "{}"];

/// A server that is published, or tries to be, on a clock that the test moves.
struct Server<'a> {
    machine: &'a Machine,
    ports: &'a Ports,
    clock: ManualClock,
    repairs: Arc<AtomicUsize>,
    looks: usize,
    stop: CancellationToken,
    managed: JoinHandle<()>,
    is_up: bool,
}

impl<'a> Server<'a> {
    async fn start(machine: &'a Machine, ports: &'a Ports) -> Self {
        let clock = ManualClock::default();
        let repairs = Arc::new(AtomicUsize::new(0));
        let counting = Counting {
            clock: clock.clone(),
            repairs: Arc::clone(&repairs),
        };
        let tailscale = Tailscale::with_program(machine.program.clone(), Arc::new(counting));
        let (published, up) = oneshot::channel();
        let stop = CancellationToken::new();
        let publication = machine.publication(ports);
        let managed = tokio::spawn({
            let stop = stop.clone();
            async move { manage(&tailscale, publication, published, stop).await }
        });
        let mut server = Self {
            machine,
            ports,
            clock,
            repairs,
            looks: 0,
            stop,
            managed,
            is_up: up.await.expect("told"),
        };
        server.has_looked().await;
        server
    }

    async fn has_looked(&mut self) {
        self.looks += 1;
        let count = self.looks;
        until("look", || self.repairs.load(Ordering::SeqCst) == count).await;
    }

    async fn looks_again(&mut self) {
        self.clock.advance(Duration::from_secs(30)).await;
        self.has_looked().await;
    }

    async fn ends(self) {
        self.stop.cancel();
        self.managed.await.expect("ends");
    }

    fn was_told(&self, words: &str) -> usize {
        told(self.machine, self.ports, words)
    }
}

fn told(machine: &Machine, ports: &Ports, words: &str) -> usize {
    let calls = machine.calls(ports);
    calls.iter().filter(|call| call.contains(words)).count()
}

fn answers(machine: &Machine, file: &str, text: &str) {
    fs::write(machine.folder.path().join(file), text).expect("written");
}

/// This server's route, with Funnel as `allowed` says.
fn ours(ports: &Ports, allowed: Value) -> String {
    let route = route_to(&ports.ours.to_string());
    let mut config: Value = serde_json::from_str(&route).expect("a route");
    config["AllowFunnel"] = allowed;
    config.to_string()
}

fn public() -> Value {
    json!({"desktop.tail.ts.net:8443": true})
}

/// Until it has connected, Tailscale says without an error that there are no
/// routes. They come back with the connection.
#[tokio::test]
async fn a_tailscale_that_has_not_connected_has_not_lost_the_route() {
    for early in EARLY {
        let ports = ports();
        let scenario = json!({ "serve": "{}", "after": route_to("{PORT}") });
        let machine = Machine::new(&scenario, &ports);
        let note = machine.publication(&ports).note;
        let server = Server::start(&machine, &ports).await;
        assert!(server.is_up);
        // The server ends meanwhile.
        answers(&machine, "status.json", early);
        answers(&machine, "serve.json", "{}");
        server.ends().await;
        assert!(note.exists(), "{early}");

        let clock = Arc::new(ManualClock::default());
        let tailscale = Tailscale::with_program(machine.program.clone(), clock);
        assert!(!clear(&tailscale, &note, ports.ours, None).await, "{early}");
        // Nor when `status` does not answer at all.
        answers(&machine, "status.json", "?");
        assert!(!clear(&tailscale, &note, ports.ours, None).await, "{early}");
        assert!(note.exists(), "{early}");
        assert_eq!(told(&machine, &ports, OFF), 0, "{early}");

        answers(&machine, "status.json", RUNNING);
        answers(&machine, "serve.json", &route_to(&ports.ours.to_string()));
        assert!(clear(&tailscale, &note, ports.ours, None).await, "{early}");
        assert_eq!(told(&machine, &ports, OFF), 1, "{early}");
        assert!(!note.exists(), "{early}");
    }
}

/// There is one note: with a new route in it, nobody would know of the old one.
#[tokio::test]
async fn nothing_new_is_published_before_the_route_at_another_port_is_down() {
    let ports = ports();
    let scenario = json!({ "serve": "{}", "status": EARLY[0], "after": route_to("{PORT}") });
    let machine = Machine::new(&scenario, &ports);
    let Publication { note, .. } = machine.publication(&ports);
    let left = json!({"host": "127.0.0.1", "localPort": ports.ours, "servePort": 443}).to_string();
    fs::write(&note, &left).expect("written");
    let mut server = Server::start(&machine, &ports).await;
    assert!(!server.is_up);
    server.looks_again().await;
    assert_eq!(server.was_told("--bg"), 0);
    assert_eq!(fs::read_to_string(&note).expect("the note"), left);

    answers(&machine, "status.json", RUNNING);
    let old = route_to(&ports.ours.to_string()).replace(":8443", ":443");
    answers(&machine, "serve.json", &old);
    server.looks_again().await;
    assert_eq!(server.was_told("serve --https=443 --set-path=/ off"), 1);
    assert_eq!(server.was_told("serve --bg --https=8443"), 1);
    server.ends().await;
    assert!(!note.exists());
}

/// It was killed, Funnel was switched on since, and Tailscale was not there when
/// the next one started.
#[tokio::test]
async fn a_route_found_on_funnel_at_the_first_look_that_succeeds_goes() {
    let ports = ports();
    let machine = Machine::new(&json!({ "serve": "{}", "serveFails": true }), &ports);
    let mut server = Server::start(&machine, &ports).await;
    assert!(!server.is_up);
    fs::remove_file(machine.folder.path().join("serve.fails")).expect("removed");
    answers(&machine, "serve.json", &ours(&ports, public()));
    server.looks_again().await;
    assert_eq!(server.was_told(OFF), 1);
    assert_eq!(server.was_told("--bg"), 0);
    server.ends().await;
}

#[tokio::test]
async fn a_route_of_ours_without_a_note_goes_from_funnel_at_the_start() {
    let ports = ports();
    for allowed in [public(), json!("?")] {
        let machine = Machine::new(&json!({ "serve": ours(&ports, allowed) }), &ports);
        assert!(!machine.publication(&ports).note.exists());
        let server = Server::start(&machine, &ports).await;
        assert!(!server.is_up);
        assert_eq!(server.was_told(OFF), 1);
        server.ends().await;
    }
}

/// Tailscale that starts anew does not answer for a moment.
#[tokio::test]
async fn a_route_goes_when_funnel_cannot_be_read_for_three_looks() {
    let ports = ports();
    let scenario = json!({ "serve": "{}", "after": route_to("{PORT}") });
    let machine = Machine::new(&scenario, &ports);
    let mut server = Server::start(&machine, &ports).await;
    assert!(server.is_up);
    let unread = ours(&ports, json!("?"));
    let read = ours(&ports, json!({}));
    for text in [&unread, &unread, &read, &unread, &unread] {
        answers(&machine, "serve.json", text);
        server.looks_again().await;
        assert_eq!(server.was_told(OFF), 0);
    }
    server.looks_again().await;
    assert_eq!(server.was_told(OFF), 1);
    // It comes back when it can be read that Funnel is off.
    answers(&machine, "serve.json", "{}");
    server.looks_again().await;
    assert_eq!(server.was_told("--bg"), 2);
    server.ends().await;
}

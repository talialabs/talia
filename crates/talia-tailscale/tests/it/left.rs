//! What talia adds to upstream's `manageTailscaleServe`: nothing is published on
//! a port that Funnel opens to the internet, and a route that a killed server
//! left goes at the next start, if it is surely that one.

use std::fs;
use std::sync::Arc;

use serde_json::{Value, json};
use talia_prims::ManualClock;
use talia_tailscale::parse::{Target, funnel_on_port};
use talia_tailscale::policy::Places;
use talia_tailscale::serve::{Publication, manage};
use talia_tailscale::{Look, Tailscale, clear, look};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use crate::managed::{Machine, Ports, ports, route_to};

const OFF: &str = "serve --https=8443 --set-path=/ off";

/// `route`, with Funnel as `allowed` says.
fn with_funnel(route: &str, allowed: Value) -> String {
    let mut config: Value = serde_json::from_str(route).expect("a route");
    config["AllowFunnel"] = allowed;
    config.to_string()
}

fn tailscale(machine: &Machine) -> Tailscale {
    Tailscale::with_program(machine.program.clone(), Arc::new(ManualClock::default()))
}

fn has_note(publication: &Publication) -> bool {
    publication.note.exists()
}

/// Starts to publish; `true` when it did. Then the server ends in order, or is
/// killed.
async fn run(machine: &Machine, ports: &Ports, killed: bool) -> bool {
    let (published, up) = oneshot::channel();
    let stop = CancellationToken::new();
    let publication = machine.publication(ports);
    let tailscale = tailscale(machine);
    let managed = tokio::spawn({
        let stop = stop.clone();
        async move { manage(&tailscale, publication, published, stop).await }
    });
    let is_up = up.await.expect("told");
    if killed {
        managed.abort();
    } else {
        stop.cancel();
    }
    let _ = managed.await;
    is_up
}

#[test]
fn funnel_counts_for_its_port_alone_and_what_is_not_understood_is_unread() {
    let read = |config: Value| funnel_on_port(&config.to_string(), 8443);
    for (config, on) in [
        (json!(null), Some(false)),
        (json!({}), Some(false)),
        (json!({"AllowFunnel": null}), Some(false)),
        (json!({"AllowFunnel": {"a.ts.net:8443": true}}), Some(true)),
        (
            json!({"AllowFunnel": {"a.ts.net:8443": false}}),
            Some(false),
        ),
        (json!({"AllowFunnel": {"a.ts.net:443": true}}), Some(false)),
        (
            json!({"Foreground": {"x": {"AllowFunnel": {"a.ts.net:8443": true}}}}),
            Some(true),
        ),
        (json!({"AllowFunnel": true}), None),
        (json!({"AllowFunnel": {"a.ts.net:8443": "yes"}}), None),
        (json!({"AllowFunnel": {"a.ts.net": true}}), None),
        (json!({"Foreground": []}), None),
        (json!([]), None),
    ] {
        assert_eq!(read(config.clone()), on, "{config}");
    }
    assert_eq!(funnel_on_port("not json", 8443), None);
}

#[tokio::test]
async fn nothing_is_published_on_a_port_with_funnel() {
    let ports = ports();
    for allowed in [json!({"desktop.tail.ts.net:8443": true}), json!("?")] {
        let scenario = json!({ "serve": with_funnel("{}", allowed) });
        let machine = Machine::new(&scenario, &ports);
        assert!(!run(&machine, &ports, false).await);
        assert_eq!(machine.calls(&ports), ["serve status --json"]);
    }
}

#[tokio::test]
async fn a_route_of_a_killed_server_goes_when_nothing_is_published_any_more() {
    let ports = ports();
    let scenario = json!({ "serve": "{}", "after": route_to("{PORT}") });
    let machine = Machine::new(&scenario, &ports);
    let publication = machine.publication(&ports);
    assert!(run(&machine, &ports, true).await);
    assert!(has_note(&publication));

    assert!(clear(&tailscale(&machine), &publication.note, ports.ours, None).await);
    assert_eq!(machine.calls(&ports).last().map(String::as_str), Some(OFF));
    assert!(!has_note(&publication));
    // Once.
    let count = machine.calls(&ports).len();
    assert!(clear(&tailscale(&machine), &publication.note, ports.ours, None).await);
    assert_eq!(machine.calls(&ports).len(), count);
}

#[tokio::test]
async fn a_server_that_ends_in_order_leaves_no_note() {
    let ports = ports();
    let scenario = json!({ "serve": "{}", "after": route_to("{PORT}") });
    let machine = Machine::new(&scenario, &ports);
    assert!(run(&machine, &ports, false).await);
    assert!(!has_note(&machine.publication(&ports)));
}

/// The next start publishes at the same place: the route is taken over.
#[tokio::test]
async fn the_same_route_is_kept() {
    let ports = ports();
    let scenario = json!({ "serve": "{}", "after": route_to("{PORT}") });
    let machine = Machine::new(&scenario, &ports);
    assert!(run(&machine, &ports, true).await);
    assert!(run(&machine, &ports, true).await);
    assert!(!machine.calls(&ports).iter().any(|call| call == OFF));
}

/// At another port the one from before goes first.
#[tokio::test]
async fn a_route_at_another_port_goes_before_the_new_one() {
    let ports = ports();
    let scenario = json!({ "serve": "{}", "after": route_to("{PORT}") });
    let machine = Machine::new(&scenario, &ports);
    assert!(run(&machine, &ports, true).await);
    let other = Publication {
        serve_port: 443,
        ..machine.publication(&ports)
    };
    let (published, up) = oneshot::channel();
    let tailscale = tailscale(&machine);
    let managed = tokio::spawn(async move {
        manage(&tailscale, other, published, CancellationToken::new()).await;
    });
    assert!(up.await.expect("told"));
    managed.abort();
    let calls = machine.calls(&ports);
    let place = |wanted: &str| calls.iter().position(|call| call.starts_with(wanted));
    assert!(place(OFF) < place("serve --bg --https=443"), "{calls:?}");
    assert!(place(OFF).is_some(), "{calls:?}");
}

#[tokio::test]
async fn a_route_that_is_not_surely_ours_stays() {
    let ports = ports();
    let noted = |port: u16| json!({"host": "127.0.0.1", "localPort": port, "servePort": 8443});
    let two = route_to("{PORT}").replace(
        r#""Handlers":{"#,
        r#""Handlers":{"/x":{"Proxy":"http://127.0.0.1:1"},"#,
    );
    // The routes, the port the note names, and what becomes of both.
    for (what, routes, port, goes, note_stays) in [
        ("ours", route_to("{PORT}"), ports.ours, true, false),
        ("beside another", two, ports.ours, true, false),
        (
            "another's by now",
            route_to("{LIVE}"),
            ports.ours,
            false,
            false,
        ),
        ("gone", "{}".to_owned(), ports.ours, false, false),
        // Its port is another program's, who may have published it.
        ("taken", route_to("{LIVE}"), ports.live, false, true),
        (
            "of the port before",
            route_to("{DEAD}"),
            ports.dead,
            true,
            false,
        ),
        ("unread", "?".to_owned(), ports.ours, false, true),
    ] {
        let machine = Machine::new(&json!({ "serve": routes }), &ports);
        let note = machine.publication(&ports).note;
        fs::write(&note, noted(port).to_string()).expect("written");
        let over = clear(&tailscale(&machine), &note, ports.ours, None).await;
        assert_eq!(over, !["unread", "taken"].contains(&what), "{what}");
        let went = machine.calls(&ports).iter().any(|call| call == OFF);
        assert_eq!(went, goes, "{what}");
        assert_eq!(note.exists(), note_stays, "{what}");
    }
}

#[tokio::test]
async fn a_route_that_was_left_goes_when_funnel_is_on_by_now() {
    let ports = ports();
    let scenario = json!({ "serve": "{}", "after": route_to("{PORT}") });
    let machine = Machine::new(&scenario, &ports);
    assert!(run(&machine, &ports, true).await);
    let mine = route_to(&ports.ours.to_string());
    let public = with_funnel(&mine, json!({"desktop.tail.ts.net:8443": true}));
    fs::write(machine.folder.path().join("serve.json"), public).expect("written");
    assert!(!run(&machine, &ports, true).await);
    assert_eq!(machine.calls(&ports).last().map(String::as_str), Some(OFF));
}

async fn looked(machine: &Machine, ports: &Ports, port: Option<u16>) -> Look {
    let places = Places {
        file: machine.folder.path().join("policy.json"),
        profile: None,
    };
    let target = Target {
        host: "127.0.0.1".to_owned(),
        port: ports.ours,
    };
    look(&tailscale(machine), &places, port, &target).await
}

#[tokio::test]
async fn a_look_says_why_not_and_changes_nothing() {
    let ports = ports();
    let status = |own: Value, state: &str| json!({"BackendState": state, "Self": own}).to_string();
    let named = json!({"DNSName": "desktop.tail.ts.net.", "CapMap": {"https": null}});
    let good = status(named.clone(), "Running");
    let funnel = with_funnel("{}", json!({"desktop.tail.ts.net:8443": true}));
    for (status, serve, why) in [
        (good.clone(), "{}".to_owned(), None),
        (good.clone(), route_to("{PORT}"), None),
        (good.clone(), funnel, Some("Funnel is on for port 8443")),
        (good.clone(), "?".to_owned(), Some("cannot be read whether")),
        (
            good.clone(),
            with_funnel("{}", json!(1)),
            Some("cannot be read whether"),
        ),
        (
            good.clone(),
            route_to("{LIVE}"),
            Some("already serves something else on port 8443"),
        ),
        (
            status(named, "Stopped"),
            "{}".to_owned(),
            Some("is not connected"),
        ),
        (
            status(json!({"CapMap": {"https": null}}), "Running"),
            "{}".to_owned(),
            Some("MagicDNS"),
        ),
        (
            status(json!({"DNSName": "a.ts.net.", "CapMap": {}}), "Running"),
            "{}".to_owned(),
            Some("HTTPS is not enabled"),
        ),
        ("?".to_owned(), "{}".to_owned(), Some("did not say")),
    ] {
        let machine = Machine::new(&json!({ "status": status, "serve": serve }), &ports);
        let said = looked(&machine, &ports, Some(8443)).await;
        match why {
            None => {
                assert_eq!(said.refused, None);
                let address = Some("https://desktop.tail.ts.net:8443");
                assert_eq!(said.address.as_deref(), address);
            }
            Some(why) => {
                let refused = said.refused.unwrap_or_default();
                assert!(refused.contains(why), "{why}: {refused}");
                assert_eq!(said.address, None);
            }
        }
        let calls = machine.calls(&ports);
        assert!(
            calls.iter().all(|call| call.ends_with("--json")),
            "{calls:?}"
        );
    }
    let machine = Machine::new(&json!({ "serve": route_to("{DEAD}") }), &ports);
    let said = looked(&machine, &ports, Some(8443)).await;
    assert_eq!(said.replaces, Some(format!("127.0.0.1:{}", ports.dead)));
}

#[tokio::test]
async fn tailscale_is_not_asked_without_a_port_or_leave() {
    let ports = ports();
    let machine = Machine::new(&json!({ "serve": "{}" }), &ports);
    assert_eq!(looked(&machine, &ports, None).await, Look::default());
    let closed =
        r#"{"schemaVersion":1,"organization":"Example Corp","limits":{"clients":["desktop"]}}"#;
    fs::write(machine.folder.path().join("policy.json"), closed).expect("written");
    let said = looked(&machine, &ports, Some(8443)).await;
    assert!(said.managed.is_some() && said.address.is_none());
    assert_eq!(machine.calls(&ports), Vec::<String>::new());
    let missing = Tailscale::with_program(
        machine.folder.path().join("none"),
        Arc::new(ManualClock::default()),
    );
    let target = Target {
        host: "127.0.0.1".to_owned(),
        port: 1,
    };
    let places = Places {
        file: machine.folder.path().join("none"),
        profile: None,
    };
    let said = look(&missing, &places, Some(443), &target).await;
    let refused = said.refused.unwrap_or_default();
    assert!(
        refused.contains("was not found on this computer"),
        "{refused}"
    );
}

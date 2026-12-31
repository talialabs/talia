//! What `talia connect` and `talia connect status` say after the running server has looked, which
//! they ask over HTTP with a session of their own.

use std::time::Duration;

use serde_json::{Value, json};
use talia_connect::Endpoint;
use talia_connect::command::Command;
use talia_tunnel::{Program, State};

use crate::commands::{ID, Person, nothing_typed, told};
use crate::service::{LOOK, Linked, Listens, a_moment, descriptor, soon};
use crate::support::START;

const HOST: &str = "https://prod-0123456789.connect.example";
const LACKING: Endpoint = Endpoint::NoName(Some(false));
const NO_TALIA: Endpoint = Endpoint::Status {
    status: 502,
    cloudflare: None,
};
pub const WELL: Endpoint = Endpoint::Status {
    status: 200,
    cloudflare: None,
};

/// A server whose address answers so, before it starts.
pub async fn a_server(endpoint: Endpoint) -> Linked {
    let server = Linked::new(ID, &[3; 32], descriptor(ID)).await;
    server.has_ids();
    server.connect("before");
    *server.script.endpoint.lock().unwrap() = endpoint;
    *server.program.lock().unwrap() = Some(Program {
        pid: 1,
        connections: 4,
        connected: true,
        protocol: Some("quic"),
    });
    server
}

pub async fn started(server: &mut Linked) -> Listens {
    server.start().await;
    server.listens().await
}

fn answers() -> Vec<Value> {
    let recorded = include_str!("../upstream/expected/link.json");
    let recorded: Value = serde_json::from_str(recorded).unwrap();
    recorded["steps"][0]["answers"].as_array().unwrap().clone()
}

pub async fn run(server: &Linked, person: Person, command: Command) -> Result<String, String> {
    let state = server.path("");
    let (service, clock) = (&server.service, &server.clock);
    told(service, clock, state, person, command, nothing_typed()).await
}

/// `talia connect` on a server that is there, as time goes on.
async fn connects(server: &Linked) -> Result<String, String> {
    server.service.answers(answers());
    let person = Person::default();
    let time = async {
        soon("it waits", || {
            person.said().contains("Linking this machine")
        })
        .await;
        loop {
            a_moment().await;
            server.clock.advance(LOOK).await;
            if server.status()["state"] == "opening" {
                server.tunnel_is(State::Connected).await;
            }
        }
    };
    tokio::select! {
        said = run(server, person.clone(), Command::Link(None)) => said,
        () = time => unreachable!(),
    }
}

#[tokio::test]
async fn a_machine_that_others_reach_says_so_and_how() {
    let mut server = a_server(WELL).await;
    let _listens = started(&mut server).await;
    let said = connects(&server).await.unwrap();
    assert_eq!(
        said,
        format!(
            "✓ This machine can be reached from anywhere: {HOST}\nOpen https://page.example on \
             any device and sign in with the same account.\nOr scan this with your phone. It opens \
             that page, where you sign in:\n\na code\n"
        )
    );

    let person = Person::default();
    let status = async |json| run(&server, person.clone(), Command::Status { json }).await;
    let said = status(false).await.unwrap();
    // Beside the answer, for who waits.
    let waits = "Checking whether other devices can reach this machine ...\n";
    assert_eq!(person.said(), waits);
    assert!(said.contains("This machine: its tunnel is open, since "));
    let found = "\n\n✓ Other devices can reach this machine · Tunnel connected · 4 connections · \
        QUIC\n";
    assert!(said.ends_with(found), "{said}");
    let said: Value = serde_json::from_str(&status(true).await.unwrap()).unwrap();
    assert_eq!(person.said(), waits, "nothing for scripts");
    assert_eq!(said["state"], "open");
    let looked = &said["reachability"];
    assert!(looked["checkedAt"].is_string());
    for (name, value) in [
        ("status", json!("reachable")),
        ("readyConnections", json!(4)),
        ("protocol", json!("quic")),
    ] {
        assert_eq!(looked[name], value, "{name}");
    }
    server.stop().await;
}

/// It is on its way for some minutes, and scripts go on.
#[tokio::test]
async fn an_address_that_is_new_and_not_known_yet_is_no_failure() {
    let mut server = a_server(LACKING).await;
    let _listens = started(&mut server).await;
    let said = connects(&server).await.unwrap();
    for part in [
        format!("The tunnel is open, but {HOST} does not lead here yet."),
        "is missing from public DNS".to_owned(),
        "#the-machines-address-does-not-resolve-or-answer\n".to_owned(),
        "Open https://page.example on any device".to_owned(),
    ] {
        assert!(said.contains(&part), "{part}: {said}");
    }
    assert!(!said.contains('✕'), "{said}");
    // A phone would not get there yet.
    assert!(!said.contains("a code"), "{said}");
    server.stop().await;
}

/// The server makes the link anew each time, and its address stays.
#[tokio::test]
async fn an_address_that_was_there_and_is_not_known_is_a_failure() {
    let mut server = a_server(LACKING).await;
    let hours = START - 3 * 3_600_000;
    let since = talia_prims::DateTimeUtc::from_millis(hours).unwrap();
    let link = json!({
        "service": server.service.address, "issuer": server.service.address, "user": "user_1",
        "credential": "the-credential", "serviceKey": "a key",
        "host": HOST.strip_prefix("https://").unwrap(),
        "tunnel": { "id": "tunnel-1", "port": 3773, "since": since.format_iso() },
        "wish": "before", "revoked": false,
    });
    server.write("secrets/connect-link.bin", &link);
    let _listens = started(&mut server).await;
    let said = connects(&server).await.unwrap_err();
    assert!(
        said.starts_with("✕ Talia Connect is NOT reachable from other devices\n"),
        "{said}"
    );
    assert!(said.contains("is missing from public DNS"), "{said}");
    server.stop().await;
}

#[tokio::test]
async fn what_does_not_pass_by_itself_is_a_failure_with_its_cause() {
    let mut server = a_server(NO_TALIA).await;
    let _listens = started(&mut server).await;
    let failure = "✕ Talia Connect is NOT reachable from other devices\n  The tunnel is up, but \
        it cannot reach the talia server on this machine.\n  Fix: Restart talia so the tunnel uses \
        the port the server listens on.\n  More info: ";
    let said = connects(&server).await.unwrap_err();
    assert!(said.starts_with(failure), "{said}");

    let status = async |json| run(&server, Person::default(), Command::Status { json }).await;
    let said = status(false).await.unwrap();
    assert!(said.contains(&format!("\n\n{failure}")), "{said}");
    let said: Value = serde_json::from_str(&status(true).await.unwrap()).unwrap();
    assert_eq!(said["reachability"]["cause"], "origin_unreachable");
    server.stop().await;
}

/// Nothing is said to be well that nobody has looked at.
#[tokio::test]
async fn a_server_that_does_not_answer_proves_nothing() {
    let mut server = a_server(WELL).await;
    let listens = started(&mut server).await;
    listens.ends();
    let said = connects(&server).await.unwrap_err();
    assert!(
        said.starts_with("✕ Could not check Talia Connect\n"),
        "{said}"
    );
    let status = async |json| run(&server, Person::default(), Command::Status { json }).await;
    let said = status(false).await.unwrap();
    assert!(said.contains("\n\ntalia did not answer, so "), "{said}");
    let said: Value = serde_json::from_str(&status(true).await.unwrap()).unwrap();
    assert_eq!(
        (&said["state"], said.get("reachability")),
        (&json!("open"), Some(&Value::Null))
    );
    server.stop().await;
}

#[tokio::test]
async fn before_there_is_a_tunnel_the_state_says_all() {
    let mut server = a_server(WELL).await;
    *server.program.lock().unwrap() = None;
    server.service.answers(answers());
    let _listens = started(&mut server).await;
    server.says("opening").await;
    let status = async |json| run(&server, Person::default(), Command::Status { json }).await;
    let said = status(false).await.unwrap();
    assert!(!said.contains('✕') && !said.contains('✓'), "{said}");
    let said: Value = serde_json::from_str(&status(true).await.unwrap()).unwrap();
    assert_eq!(said["reachability"]["cause"], "connector_not_running");
    server.stop().await;
}

/// Whoever takes the request and says nothing holds nobody up for ever.
#[tokio::test]
async fn status_ends_when_the_server_does_not() {
    let mut server = a_server(WELL).await;
    server.service.answers(answers());
    let _listens = started(&mut server).await;
    server.says("opening").await;
    let silent = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let origin = format!("http://{}", silent.local_addr().unwrap());
    let record = json!({ "version": 1, "pid": std::process::id(), "origin": origin });
    server.write("server-runtime.json", &record);

    let person = Person::who_hurries();
    let is_over = std::cell::Cell::new(false);
    let time = async {
        let _connection = silent.accept().await.unwrap();
        a_moment().await;
        server.clock.advance(Duration::from_secs(39)).await;
        a_moment().await;
        is_over.set(true);
        server.clock.advance(Duration::from_secs(1)).await;
        std::future::pending::<()>().await;
    };
    let status = tokio::select! {
        said = run(&server, person, Command::Status { json: true }) => said.unwrap(),
        () = time => unreachable!(),
    };
    assert!(is_over.get(), "{status}");
    assert!(status.contains("\"reachability\":null"), "{status}");
    server.stop().await;
}

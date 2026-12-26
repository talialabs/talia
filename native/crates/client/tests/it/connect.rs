//! A real server over Talia Connect: the account service is a stand-in, the server's own rules for
//! a device's key and its proofs are not.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use talia_native_client::attached::Source;
use talia_native_client::connect::{Account, Place, SignIn};
use talia_native_client::connection::State;
use talia_native_client::{Action, Call, Client, Event, Pairing, Store, http};
use talia_native_testing::{Home, PATIENCE, Server};

use crate::{ONE_AT_A_TIME, event, until};

#[allow(dead_code, reason = "the module's own tests use the rest of it")]
#[path = "../../src/connect/tests/stand_in.rs"]
mod stand_in;

use stand_in::{Real, StandIn};

/// The browser of a person who says yes.
async fn say_yes(there: &StandIn, asked: &Mutex<Option<String>>) {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let address = loop {
        let address = asked.lock().expect("the address").clone();
        if let Some(address) = address {
            break address;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    };
    let back = there.came_back(&address);
    let (_, back) = back.split_once("://").expect("an address");
    let (host, path) = back.split_once('/').expect("a path");
    let mut stream = tokio::net::TcpStream::connect(host).await.expect("the app");
    let sent = format!("GET /{path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
    stream.write_all(sent.as_bytes()).await.expect("sent");
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).await.expect("an answer");
}

#[tokio::test]
async fn a_server_of_the_account_is_used_without_pairing() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let home = Home::new();
    let server = Server::start(&home, 0).await;
    let there = StandIn::start().await;
    // The real clock: the server looks at the time of each proof.
    let since = std::time::SystemTime::UNIX_EPOCH
        .elapsed()
        .expect("a clock");
    let now = i64::try_from(since.as_millis()).expect("a time");
    there.now.store(now, std::sync::atomic::Ordering::SeqCst);
    let environment = http::environment(&server.origin).await.expect("a server");
    *there.real.lock().expect("a server") = Some(Real {
        environment_id: environment.environment_id,
        origin: server.origin.clone(),
        code: Pairing::parse(&server.pairing_url).expect("a link").code,
    });

    let place = Place::read(|name| there.variable(name)).expect("a place");
    let store = Store::in_home(&home.path().join("home"));
    let account = Account::open_at(store, place, 0).expect("a thread");
    account.reaches(|now| *now != SignIn::Loading).await;
    let asked = Arc::new(Mutex::new(None));
    let kept = Arc::clone(&asked);
    account.sign_in(move |address| {
        *kept.lock().expect("the address") = Some(address.to_owned());
        true
    });
    let signed_in = async {
        say_yes(&there, &asked).await;
        account
            .reaches(|now| matches!(now, SignIn::In { .. }))
            .await;
    };
    let signed_in = tokio::time::timeout(PATIENCE, signed_in).await;
    signed_in.expect("somebody is signed in");

    let machines = account.machines().await.expect("the machines");
    let machine = { account.machine(&machines[0].environment_id) }.expect("signed in");
    let mut client = Client::start_over_connect(machine, None, || {}).expect("a thread");
    until(&mut client, "the connection", |view| {
        matches!(view.connection, State::Connected { .. })
    })
    .await;
    // Over the socket, and with a request of its own.
    client.act(Action::Call {
        number: 1,
        call: Call::read("server.getConfig", serde_json::json!({})),
    });
    let answer = event(&mut client).await;
    assert!(
        matches!(
            &answer,
            Event::Answered {
                number: 1,
                answer: Ok(_)
            }
        ),
        "{answer:?}"
    );
    client.act(Action::Fetch {
        number: 2,
        source: Source::Own("/api/auth/session".to_owned()),
        decode: |_| None,
    });
    let answer = event(&mut client).await;
    let Event::Fetched {
        number: 2,
        file: Ok(file),
    } = &answer
    else {
        panic!("{answer:?}");
    };
    let said: serde_json::Value = serde_json::from_slice(&file.bytes).expect("JSON");
    assert_eq!(said["authenticated"], true, "{said}");
    assert_eq!(said["sessionMethod"], "dpop-access-token", "{said}");

    account.sign_out();
    until(&mut client, "the end of it", |view| {
        matches!(view.connection, State::Blocked { .. })
    })
    .await;
}

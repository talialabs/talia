//! A real server over Talia Connect: the account service is a stand-in, the server's own rules for
//! a device's key and its proofs are not.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use talia_native_client::access;
use talia_native_client::attached::Source;
use talia_native_client::connect::{
    Account, Ask, Failure, Heard, Known, LinkState, Place, SignIn, Told,
};
use talia_native_client::connection::State;
use talia_native_client::{Action, Call, Client, Event, Pairing, Route, Session, Store, http};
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

/// The account service with `server` as its machine, and an app that is signed in there.
async fn signed_in(home: &Home, server: &Server) -> (Arc<StandIn>, Account) {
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
    (there, account)
}

#[tokio::test]
async fn a_server_of_the_account_is_used_without_pairing() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let home = Home::new();
    let server = Server::start(&home, 0).await;
    let (_there, account) = signed_in(&home, &server).await;

    let machines = account.machines().await.expect("the machines");
    let machine = { account.machine(&machines[0].environment_id) }.expect("signed in");
    let mut client = Client::start_over(Route::over_connect("", machine), Vec::new(), None, || {})
        .expect("a thread");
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

async fn heard(client: &mut Client) -> Heard {
    loop {
        if let Event::Connect { heard, .. } = event(client).await {
            return heard;
        }
    }
}

/// The server signs that it is the one, takes no link of a service that is not reached over
/// `https`, as this stand-in, and says so: then the service has to forget the link again.
#[tokio::test]
async fn a_server_answers_the_switch_of_the_app() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let home = Home::new();
    let server = Server::start(&home, 0).await;
    let session = server.pair().await;
    let (there, account) = signed_in(&home, &server).await;
    let mut client = Client::start(session, || {}).expect("a thread");
    until(&mut client, "the connection", |view| {
        matches!(view.connection, State::Connected { .. })
    })
    .await;

    let ask = Ask::State;
    client.act(Action::Connect { number: 1, ask });
    let said = heard(&mut client).await;
    let Heard::State(Known::Read(state)) = &said else {
        panic!("{said:?}");
    };
    assert!(!state.is_on() && state.linkable_here(), "{state:?}");

    let mut press = async |number, on| {
        let account = account.clone();
        let ask = Ask::Switch {
            account,
            on,
            replaces: false,
        };
        client.act(Action::Connect { number, ask });
        loop {
            if let Heard::Told(Told::Done(done)) = heard(&mut client).await {
                return done;
            }
        }
    };
    let failure = press(2, true).await.expect_err("no secure service");
    assert!(
        failure
            .words
            .ends_with("must be a secure absolute HTTPS URL."),
        "{failure:?}"
    );
    let links = "/v1/client/environment-links";
    assert_eq!(there.count(links), 1);
    assert!(there.unlinked.load(std::sync::atomic::Ordering::SeqCst));
    assert_eq!(press(3, false).await, Ok(None));
}

async fn stands(client: &mut Client) -> LinkState {
    let ask = Ask::State;
    client.act(Action::Connect { number: 1, ask });
    match heard(client).await {
        Heard::State(Known::Read(state)) => state,
        said => panic!("{said:?}"),
    }
}

/// Switches it on, up to the end. This server takes no link of a service that is not reached over
/// `https`, as the stand-in, which it says after it has looked at who asks.
async fn pressed(client: &mut Client, account: &Account) -> (Vec<Session>, Failure) {
    let ask = Ask::Switch {
        account: account.clone(),
        on: true,
        replaces: true,
    };
    client.act(Action::Connect { number: 2, ask });
    let mut renewed = Vec::new();
    loop {
        match heard(client).await {
            Heard::Told(Told::Renewed(ways)) => renewed.extend(ways),
            Heard::Told(Told::Done(done)) => {
                return (renewed, done.expect_err("no secure service"));
            }
            _ => {}
        }
    }
}

async fn connected(session: &Session) -> Client {
    let mut client = Client::start(session.clone(), || {}).expect("a thread");
    until(&mut client, "the connection", |view| {
        matches!(view.connection, State::Connected { .. })
    })
    .await;
    client
}

const CONFIGURE: &str = "relay:configure";
const NOT_SECURE: &str = "must be a secure absolute HTTPS URL.";

/// The real server's rule: a press gives the right to a sign-in that was paired as this app, to that
/// session and to no other.
#[tokio::test]
async fn a_real_server_gives_the_right_to_the_paired_app_at_the_press() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let home = Home::new();
    let server = Server::start(&home, 0).await;
    let first = server.pair().await;
    let link = server.new_pairing_url(&first).await;
    let link = Pairing::parse(&link).expect("a link");
    let session = http::pair(&link).await.expect("a session");
    let (_there, account) = signed_in(&home, &server).await;
    let mut client = connected(&session).await;

    let state = stands(&mut client).await;
    assert!(!state.linkable_here(), "{state:?}");
    let (_, before) = http::own_session(&session).await.expect("a session");
    assert!(!before.iter().any(|scope| scope == CONFIGURE), "{before:?}");

    let (renewed, failure) = pressed(&mut client, &account).await;
    assert!(failure.words.ends_with(NOT_SECURE), "{failure:?}");
    assert_eq!(renewed, []);
    let (_, now) = http::own_session(&session).await.expect("a session");
    let mut expected = before;
    expected.push(CONFIGURE.to_owned());
    let sorted = |mut scopes: Vec<String>| {
        scopes.sort();
        scopes
    };
    assert_eq!(sorted(now), sorted(expected));
    assert!(stands(&mut client).await.linkable_here());
}

/// Exactly such a sign-in as the app had before it paired itself: it is not given the right, and
/// gives its place to one that is.
#[tokio::test]
async fn a_real_server_gives_an_old_sign_in_a_new_one_in_its_place() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let home = Home::new();
    let server = Server::start(&home, 0).await;
    let old = server.issued(&home, &[]).await;
    let store = Store::in_home(&home.path().join("home"));
    store.save(&old).expect("saved");
    let (_there, account) = signed_in(&home, &server).await;
    let mut client = connected(&old).await;
    assert!(!stands(&mut client).await.linkable_here());

    let (renewed, failure) = pressed(&mut client, &account).await;
    assert!(failure.words.ends_with(NOT_SECURE), "{failure:?}");
    let new = store.open(&old.environment_id).expect("saved");
    let new = new.expect("a token");
    assert_eq!(renewed, [new.clone()]);
    let (old_id, had) = http::own_session(&old).await.expect("still good");
    let (new_id, has) = http::own_session(&new).await.expect("a session");
    assert_ne!(old_id, new_id);
    assert!(!had.iter().any(|scope| scope == CONFIGURE), "{had:?}");
    assert!(has.iter().any(|scope| scope == CONFIGURE), "{has:?}");
    assert!(had.iter().all(|scope| has.contains(scope)), "{has:?}");
    assert_eq!(
        store.replaced_sign_ins(&old.environment_id),
        [old_id.as_str()]
    );

    // It opens the socket too, and ends the one before.
    let mut client = connected(&new).await;
    assert!(stands(&mut client).await.linkable_here());
    client.act(Action::Access {
        number: 3,
        ask: access::Ask::RevokeClient { session_id: old_id },
    });
    let answer = event(&mut client).await;
    let ended = matches!(
        &answer,
        Event::Access {
            answer: Ok(access::Reply::Revoked(true)),
            ..
        }
    );
    assert!(ended, "{answer:?}");
    http::own_session(&old).await.expect_err("it is over");
    http::own_session(&new).await.expect("it is not");
}

/// One that somebody made for less gets nothing, and stays as it is.
#[tokio::test]
async fn a_real_server_gives_nothing_to_a_sign_in_for_less() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let home = Home::new();
    let server = Server::start(&home, 0).await;
    let scopes = ["orchestration:read", "relay:read", "relay:write"];
    let less = server.issued(&home, &scopes).await;
    let store = Store::in_home(&home.path().join("home"));
    store.save(&less).expect("saved");
    let (_there, account) = signed_in(&home, &server).await;
    let mut client = connected(&less).await;

    let (renewed, failure) = pressed(&mut client, &account).await;
    assert!(failure.words.contains("permission"), "{failure:?}");
    assert_eq!(renewed, []);
    let kept = store.open(&less.environment_id).expect("saved");
    assert_eq!(kept.expect("a token"), less);
    let (_, has) = http::own_session(&less).await.expect("a session");
    assert_eq!(has.len(), scopes.len(), "{has:?}");
}

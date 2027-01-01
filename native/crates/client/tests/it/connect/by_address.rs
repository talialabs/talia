//! Pairing with a real server by its address, with this device's key and nobody signed in: the
//! server's own rules for codes, for what they give and for its end.

use serde_json::{Value, json};
use talia_native_client::connect::{DeviceKey, given_by, learned_by, pair_by_address_blocking};
use talia_native_client::connection::WayOut;
use talia_native_client::failure::Cause;
use talia_native_client::time::millis;
use talia_native_testing::token_of;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use super::*;

pub(super) const DAY: i64 = 24 * 60 * 60 * 1000;

/// An app that nobody is signed in to.
async fn signed_out(home: &Home) -> (Arc<StandIn>, Account) {
    let there = StandIn::start().await;
    let place = Place::read(|name| there.variable(name)).expect("a place");
    let store = Store::in_home(&home.path().join("home"));
    let account = Account::open_at(store, place, 0).expect("a thread");
    account.reaches(|now| *now != SignIn::Loading).await;
    (there, account)
}

async fn pairs(link: Pairing, key: &DeviceKey) -> Session {
    let key = key.clone();
    let paired = move || pair_by_address_blocking(&link, None, Some(&key));
    let paired = tokio::task::spawn_blocking(paired).await.expect("it ran");
    paired.expect("a session")
}

fn opens(session: &Session, key: &DeviceKey) -> Client {
    let route = Route::paired_with(&session.origin, session.clone(), Some(key));
    Client::start_over(route, Vec::new(), None, || {}).expect("a thread")
}

pub(super) async fn is_connected(client: &mut Client) {
    until(client, "the connection", |view| {
        matches!(view.connection, State::Connected { .. })
    })
    .await;
}

/// It is not let in because its owner removed it, and does not try again by itself.
async fn is_refused(client: &mut Client) {
    let view = until(client, "the refusal", |view| {
        matches!(view.connection, State::Blocked { .. })
    })
    .await;
    let State::Blocked { reason, way_out } = &view.connection else {
        unreachable!("it is blocked");
    };
    assert_eq!(reason.stop.cause, Some(Cause::SessionRevoked));
    assert_eq!(*way_out, WayOut::Pair);
}

/// Posts `body`, or gets without one, and hangs up.
pub(super) async fn says(
    origin: &str,
    path: &str,
    authorization: &str,
    body: Option<Value>,
) -> (String, Value) {
    let host = origin.strip_prefix("http://").expect("plain");
    let method = if body.is_some() { "POST" } else { "GET" };
    let body = body.map_or_else(String::new, |body| body.to_string());
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\
         Authorization: {authorization}\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\n\r\n{body}",
        body.len()
    );
    let mut socket = tokio::net::TcpStream::connect(host)
        .await
        .expect("it listens");
    let sent = socket.write_all(request.as_bytes()).await;
    sent.expect("it reads");
    let mut answer = String::new();
    let read = socket.read_to_string(&mut answer).await;
    read.expect("text");
    let (head, body) = answer.split_once("\r\n\r\n").expect("an answer");
    let status = head.split(' ').nth(1).expect("a status").to_owned();
    (status, serde_json::from_str(body).expect("JSON"))
}

/// What the server says of the session that the client goes by.
pub(super) async fn own(client: &mut Client) -> Value {
    client.act(Action::Fetch {
        number: 1,
        source: Source::Own("/api/auth/session".to_owned()),
        decode: |_| None,
    });
    let answer = event(client).await;
    let Event::Fetched { file: Ok(file), .. } = &answer else {
        panic!("{answer:?}");
    };
    serde_json::from_slice(&file.bytes).expect("JSON")
}

/// Paired twice, as after "Pair again": the owner removes one of the two in the list.
#[tokio::test]
async fn removing_the_device_at_the_machine_ends_all_of_its_sessions() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let home = Home::new();
    let server = Server::start(&home, 0).await;
    let owner = server.pair().await;
    let (_there, account) = signed_out(&home).await;
    let key = account.device_key();
    let link = Pairing::parse(&server.new_pairing_url(&owner).await).expect("a link");
    let sessions = [
        pairs(link, &key).await,
        // What `talia pair` prints.
        pairs(server.pair_command(&home, None).await, &key).await,
    ];
    let mut clients = Vec::new();
    for session in &sessions {
        assert!(token_of(session).starts_with("DPoP "));
        assert!(!session.ends_in_an_hour());
        let mut client = opens(session, &key);
        is_connected(&mut client).await;
        clients.push(client);
    }
    let its = own(&mut clients[0]).await;
    assert_eq!(its["sessionMethod"], "dpop-access-token", "{its}");

    let by_owner = format!("Bearer {}", token_of(&owner));
    let one = json!({ "sessionId": its["sessionId"] });
    let revoke = "/api/auth/clients/revoke";
    let said = says(&server.origin, revoke, &by_owner, Some(one)).await;
    assert_eq!(said, ("200".to_owned(), json!({"revoked": true})));
    for client in &mut clients {
        is_refused(client).await;
    }
    // Nor is it let in at its next start, and whoever removed it stays.
    for session in &sessions {
        is_refused(&mut opens(session, &key)).await;
    }
    http::own_session(&owner).await.expect("the owner's");
}

/// The rights and the end are those of a plain pairing with such a code.
#[tokio::test]
async fn the_code_a_starting_server_prints_gives_what_it_gave_before() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let (home, other) = (Home::new(), Home::new());
    let server = Server::start(&home, 0).await;
    let as_before = Server::start(&other, 0).await;
    let (_, mut before) = http::own_session(&as_before.pair().await)
        .await
        .expect("a session");
    before.sort();
    let (_there, account) = signed_out(&home).await;
    let link = Pairing::parse(&server.pairing_url).expect("a link");
    let session = pairs(link, &account.device_key()).await;

    let token = token_of(&session);
    assert!(!token.starts_with("DPoP"), "it is a plain one");
    assert!(!session.ends_in_an_hour());
    let (_, mut rights) = http::own_session(&session).await.expect("a session");
    rights.sort();
    assert_eq!(rights, before);
    let path = "/api/auth/session";
    let (_, its) = says(&server.origin, path, &format!("Bearer {token}"), None).await;
    let end = its["expiresAt"].as_str().and_then(millis).expect("its end");
    let now = std::time::SystemTime::UNIX_EPOCH.elapsed();
    let now = i64::try_from(now.expect("a clock").as_millis()).expect("a time");
    let left = end - now;
    assert!((29 * DAY..=30 * DAY).contains(&left), "{left}");
    is_connected(&mut opens(&session, &account.device_key())).await;
}

/// An app from before sends all that is saved as a plain token. To the server that is one it does
/// not know, so the app says "pair again", as at the end of any other.
#[tokio::test]
async fn what_an_app_from_before_sends_is_a_token_that_no_server_knows() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let home = Home::new();
    let server = Server::start(&home, 0).await;
    let (_there, account) = signed_out(&home).await;
    let link = server.pair_command(&home, None).await;
    let session = pairs(link, &account.device_key()).await;
    let saved = token_of(&session);
    let bare = saved.strip_prefix("DPoP ").expect("it is bound");
    let mut answers = Vec::new();
    for sent in [&*saved, bare, "made-up"] {
        let path = "/api/auth/pairing-token";
        let sent = format!("Bearer {sent}");
        let (status, mut said) = says(&server.origin, path, &sent, Some(json!({}))).await;
        assert_eq!(status, "401", "{said}");
        said["traceId"].take();
        answers.push(said);
    }
    assert_eq!(answers[0], answers[2]);
    assert_eq!(answers[0]["_tag"], "EnvironmentAuthInvalidError");
}

/// The account and the pairing use one key, so the owner has one device to remove.
#[tokio::test]
async fn a_session_of_the_account_and_one_of_an_address_end_together() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let home = Home::new();
    let server = Server::start(&home, 0).await;
    let owner = server.issued(&home).await;
    let (_there, account) = signed_in(&home, &server).await;
    let machines = account.machines().await.expect("the machines");
    let machine = { account.machine(&machines[0].environment_id) }.expect("signed in");
    let over_account = Route::over_connect("", machine);
    let mut over_account =
        Client::start_over(over_account, Vec::new(), None, || {}).expect("a thread");
    is_connected(&mut over_account).await;
    let key = account.device_key();
    let session = pairs(server.pair_command(&home, None).await, &key).await;
    let mut at_address = opens(&session, &key);
    is_connected(&mut at_address).await;

    let its = own(&mut at_address).await;
    let by_owner = format!("Bearer {}", token_of(&owner));
    let one = json!({ "sessionId": its["sessionId"] });
    let revoke = "/api/auth/clients/revoke";
    let said = says(&server.origin, revoke, &by_owner, Some(one)).await;
    assert_eq!(said, ("200".to_owned(), json!({"revoked": true})));
    is_refused(&mut at_address).await;
    until(&mut over_account, "the end of it", |view| {
        !matches!(view.connection, State::Connected { .. })
    })
    .await;
}

/// The app draws the browser tabs of the server on its computer, also where its sign-in is bound to
/// the device's key: the proof names the server's address, and the way there is a file.
#[cfg(unix)]
#[tokio::test]
async fn a_session_that_is_bound_to_the_key_draws_the_tabs_of_its_server() {
    use talia_native_client::browser::Seen;
    use talia_native_client::browser::host::Host;

    let _turn = ONE_AT_A_TIME.lock().await;
    let home = Home::new();
    let server = Server::start(&home, 0).await;
    let (_there, account) = signed_out(&home).await;
    let key = account.device_key();
    let session = pairs(server.pair_command(&home, None).await, &key).await;
    assert!(token_of(&session).starts_with("DPoP "));
    let mut client = opens(&session, &key);
    is_connected(&mut client).await;
    let host = Host::new(home.path().join("base/userdata"), || {});
    client.act(Action::Host {
        number: 7,
        host: host.clone(),
    });
    let said = event(&mut client).await;
    assert!(
        matches!(
            said,
            Event::Seen {
                number: 7,
                seen: Seen::Open
            }
        ),
        "{said:?}: {:?}",
        host.why_not()
    );
    assert!(host.is_open());
}

/// Another address of the server, for which it gives a session over the one that pairing gave: it
/// may do the same but for one right, and each ends as the owner of the machine expects.
#[tokio::test]
async fn a_session_for_another_address_may_do_no_more_and_ends_with_the_device() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let home = Home::new();
    let server = Server::start(&home, 0).await;
    let owner = server.pair().await;
    let (_there, account) = signed_out(&home).await;
    let key = account.device_key();
    let session = pairs(server.pair_command(&home, None).await, &key).await;
    let other = server.origin.replace("127.0.0.1", "0.0.0.0");
    assert_ne!(other, server.origin);

    let learn = || learned_by(&session, &key, &other);
    let (first, second) = (learn().await, learn().await);
    let (first, second) = (first.expect("a session"), second.expect("a session"));
    assert_eq!(first.origin, other);
    assert_ne!(token_of(&first), token_of(&session));
    let mut paired = opens(&session, &key);
    let mut at_other = opens(&first, &key);
    let mut again = opens(&second, &key);
    let mut rights = Vec::new();
    for client in [&mut paired, &mut at_other, &mut again] {
        is_connected(client).await;
        rights.push(own(client).await);
    }
    let of = |its: &Value| -> Vec<String> {
        let all = its["permissions"].as_array().or(its["scopes"].as_array());
        let all = all.expect("its rights").iter();
        let all = all.map(|one| one.as_str().expect("a name").to_owned());
        all.filter(|one| one != "relay:configure").collect()
    };
    assert!(!of(&rights[0]).is_empty());
    assert_eq!(of(&rights[0]), of(&rights[1]));
    assert_ne!(rights[0]["sessionId"], rights[1]["sessionId"]);

    let by_owner = format!("Bearer {}", token_of(&owner));
    let one = json!({ "sessionId": rights[0]["sessionId"] });
    let revoke = "/api/auth/clients/revoke";
    let said = says(&server.origin, revoke, &by_owner, Some(one)).await;
    assert_eq!(said, ("200".to_owned(), json!({"revoked": true})));
    for client in [&mut paired, &mut at_other, &mut again] {
        is_refused(client).await;
    }
}

/// The same with the plain session that this app has over SSH. When the machine is removed, it ends that
/// one, and the server the other with it.
#[tokio::test]
async fn what_a_plain_session_gets_for_this_devices_key_ends_with_it() {
    const SSH: &str = "http://0123456789abcdef.ssh.invalid";
    let _turn = ONE_AT_A_TIME.lock().await;
    let home = Home::new();
    let server = Server::start(&home, 0).await;
    let first = server.pair().await;
    // With an ordinary code, which the first one may make. That one stays.
    let link = Pairing::parse(&server.new_pairing_url(&first).await).expect("a link");
    let bystander = http::pair(&link).await.expect("a session");
    assert!(!token_of(&first).starts_with("DPoP "));
    // An app asks for one only where the server says that it gives them.
    let path = "/.well-known/t3/environment";
    let (_, told) = says(&server.origin, path, "", None).await;
    assert_eq!(told["capabilities"]["ownKeyPairing"], true, "{told}");
    let (_there, account) = signed_out(&home).await;
    let key = account.device_key();
    let other = server.origin.replace("127.0.0.1", "0.0.0.0");
    let given = given_by(&first, SSH, &key, &other).await;
    let given = given.expect("a session");
    assert_eq!(given.origin, other);
    assert!(token_of(&given).starts_with("DPoP "));
    let mut client = opens(&given, &key);
    is_connected(&mut client).await;
    let its = own(&mut client).await;
    let may = its["permissions"].as_array().or(its["scopes"].as_array());
    let mut may: Vec<_> = { may.expect("its rights").iter() }
        .map(|one| one.as_str().expect("a name").to_owned())
        .collect();
    let (_, mut before) = http::own_session(&first).await.expect("the first one");
    before.retain(|one| one != "relay:configure");
    before.sort();
    may.sort();
    assert_eq!(may, before);

    let folder = tempfile::tempdir().expect("a folder");
    let store = Store::new(folder.path());
    let saved = Session {
        origin: SSH.to_owned(),
        ..first.clone()
    };
    store.save(&saved).expect("saved");
    let ending = store.given_over_ssh(&first.environment_id).expect("SSH");
    let door = server.origin.clone();
    let ended = tokio::task::spawn_blocking(move || ending.end_blocking(&key, Some(&door)));
    ended.await.expect("it ran");
    assert!(http::own_session(&first).await.is_err(), "it is not ended");
    // The connection that is open is cut off: the client has asked for nothing since.
    is_refused(&mut client).await;
    http::own_session(&bystander).await.expect("another one's");
}

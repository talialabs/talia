//! A session that a client without a key gets for the key of its own device: it is good for that key
//! alone, may do no more than the first one and ends with it.

use std::time::Duration;

use axum::body::Body;
use axum::http::Request;
use serde_json::{Value, json};

use crate::desktop::app;
use crate::home::{at_home, is_elsewhere, socket};
use crate::proofs::{Phone, exchange, exchanging, renewing};
use crate::support::{Answer, Server, SignedIn, get_with, post};

const DAY: Duration = Duration::from_hours(24);
const TOKEN: (&str, &str) = ("POST", "/oauth/token");

/// What came of such a code.
struct Given {
    id: String,
    token: String,
    scope: String,
    expires_in: i64,
}

fn read(answer: &Answer) -> Value {
    assert_eq!(answer.status, 200, "{}", answer.body);
    serde_json::from_str(&answer.body).unwrap()
}

/// Asks with the session `by` for a code.
async fn code(server: &Server, by: &SignedIn, body: Value) -> Answer {
    let bearer = by.bearer();
    let shown = [("authorization", bearer.as_str())];
    let asked = post("/api/auth/pairing-token", &body, &shown);
    server.send(asked).await
}

async fn own_code(server: &Server, by: &SignedIn, phone: &Phone) -> String {
    let body = json!({ "ownKeyThumbprint": phone.thumbprint(), "label": "By SSH (Tailscale)" });
    let made = read(&code(server, by, body).await);
    assert_eq!(made["endsWith"], by.id);
    made["credential"].as_str().unwrap().to_owned()
}

fn given(answer: &Answer) -> Given {
    let said = read(answer);
    assert_eq!(said["token_type"], "DPoP");
    let text = |name: &str| said[name].as_str().unwrap_or_default().to_owned();
    Given {
        id: text("session_id"),
        token: text("access_token"),
        scope: text("scope"),
        expires_in: said["expires_in"].as_i64().unwrap(),
    }
}

async fn gets(server: &Server, by: &SignedIn, phone: &Phone, name: &str) -> Given {
    let code = own_code(server, by, phone).await;
    let proof = phone.proof(server, name, TOKEN, None);
    let given = given(&exchange(server, &code, Some(proof)).await);
    assert!(!given.id.is_empty());
    given
}

/// Asks for something with a token that is bound to the key of `phone`.
async fn asks(
    server: &Server,
    phone: &Phone,
    token: &str,
    id: &str,
    path: &str,
    body: Option<Value>,
) -> Answer {
    let method = if body.is_some() { "POST" } else { "GET" };
    let proof = phone.proof(server, id, (method, path), Some(token));
    let authorization = format!("DPoP {token}");
    let shown = [("authorization", authorization.as_str()), ("dpop", &proof)];
    let request = match body {
        Some(body) => post(path, &body, &shown),
        None => get_with(path, &shown),
    };
    server.send(request).await
}

async fn is_in(server: &Server, phone: &Phone, token: &str, id: &str) -> bool {
    let who = asks(server, phone, token, id, "/api/auth/session", None).await;
    read(&who)["authenticated"] == true
}

async fn is_signed_in(server: &Server, one: &SignedIn) -> bool {
    server.who_is(&[("cookie", &one.cookie)]).await["authenticated"] == true
}

async fn ends(server: &Server, by: &SignedIn, session: &str) -> Answer {
    let body = json!({ "sessionId": session });
    let shown = [("cookie", by.cookie.as_str())];
    let asked = post("/api/auth/clients/revoke", &body, &shown);
    server.send(asked).await
}

async fn renews(server: &Server, phone: &Phone, token: &str, id: &str) -> Answer {
    let form = format!(
        "grant_type=urn:ietf:params:oauth:grant-type:token-exchange&subject_token={token}\
         &subject_token_type=urn:ietf:params:oauth:token-type:access_token\
         &requested_token_type=urn:ietf:params:oauth:token-type:access_token"
    );
    let request = Request::post("/oauth/token")
        .header("content-type", "application/x-www-form-urlencoded")
        .header("dpop", phone.proof(server, id, TOKEN, None));
    server.send(request.body(Body::from(form)).unwrap()).await
}

#[tokio::test]
async fn it_is_for_that_key_alone_and_may_do_no_more_than_the_first_one() {
    let server = Server::unscripted().await;
    let (first, phone) = (server.sign_in().await, Phone::new());
    let code = own_code(&server, &first, &phone).await;
    let other = Phone::called("another phone");
    let proof = other.proof(&server, "other", TOKEN, None);
    assert_ne!(exchange(&server, &code, Some(proof)).await.status, 200);
    assert_ne!(exchange(&server, &code, None).await.status, 200);
    let browser = json!({ "credential": code });
    let browser = post("/api/auth/browser-session", &browser, &[]);
    assert_ne!(server.send(browser).await.status, 200);

    let proof = phone.proof(&server, "own", TOKEN, None);
    let one = given(&exchange(&server, &code, Some(proof)).await);
    let me = server.who_is(&[("cookie", &first.cookie)]).await;
    let may: Vec<&str> = { me["permissions"].as_array().unwrap().iter() }
        .filter_map(Value::as_str)
        .collect();
    assert!(
        may.contains(&"relay:configure"),
        "the printed code gives it"
    );
    let may: Vec<&str> = may
        .into_iter()
        .filter(|one| *one != "relay:configure")
        .collect();
    assert_eq!(one.scope.split(' ').collect::<Vec<_>>(), may);
    assert!(is_in(&server, &phone, &one.token, "in").await);
    assert!(!is_in(&server, &other, &one.token, "not in").await);
}

#[tokio::test]
async fn what_makes_no_sense_with_it_is_refused() {
    let server = Server::unscripted().await;
    let first = server.sign_in().await;
    let key = Phone::new().thumbprint();
    for body in [
        json!({ "ownKeyThumbprint": "short" }),
        json!({ "ownKeyThumbprint": null }),
        json!({ "ownKeyThumbprint": key, "bindToSessionKey": true }),
        json!({ "ownKeyThumbprint": key, "access": "auto" }),
        json!({ "ownKeyThumbprint": key, "scopes": [] }),
        json!({ "ownKeyThumbprint": key, "scopes": ["orchestration:read", "relay:configure"] }),
    ] {
        let answer = code(&server, &first, body.clone()).await;
        assert_eq!(answer.status, 400, "{body}");
    }
}

#[tokio::test]
async fn it_ends_when_the_first_one_is_revoked_and_so_does_what_it_got_for_its_key() {
    let server = Server::unscripted().await;
    let (person, first) = (server.sign_in().await, server.sign_in().await);
    let phone = Phone::new();
    let one = gets(&server, &first, &phone, "one").await;
    let bound = json!({ "bindToSessionKey": true, "scopes": ["orchestration:read"] });
    let path = "/api/auth/pairing-token";
    let made = read(&asks(&server, &phone, &one.token, "more", path, Some(bound)).await);
    let proof = phone.proof(&server, "further", TOKEN, None);
    let more = made["credential"].as_str().unwrap();
    let more = given(&exchange(&server, more, Some(proof)).await);
    let unused = own_code(&server, &first, &phone).await;
    let socket = server.sessions.connected(&Server::session(&one.id)).await;
    server.settled().await;
    assert!(is_in(&server, &phone, &more.token, "before").await);

    assert_eq!(
        ends(&server, &person, &first.id).await.body,
        "{\"revoked\":true}"
    );
    assert!(!is_in(&server, &phone, &one.token, "first").await);
    assert!(!is_in(&server, &phone, &more.token, "second").await);
    assert_ne!(
        renews(&server, &phone, &one.token, "renewed").await.status,
        200
    );
    let proof = phone.proof(&server, "unused", TOKEN, None);
    assert_ne!(exchange(&server, &unused, Some(proof)).await.status, 200);
    let ended = tokio::time::timeout(Duration::from_secs(5), socket.ended.cancelled()).await;
    ended.expect("its socket ends");
    assert!(is_signed_in(&server, &person).await);
}

#[tokio::test]
async fn no_renewal_takes_it_past_the_end_of_the_first_one() {
    let server = Server::unscripted().await;
    let (first, phone) = (server.sign_in().await, Phone::new());
    let one = gets(&server, &first, &phone, "one").await;
    assert_eq!(one.expires_in, 60 * 60);
    server.clock.advance(20 * DAY).await;
    let renewed = given(&renews(&server, &phone, &one.token, "day 20").await);
    server
        .clock
        .advance(10 * DAY - Duration::from_mins(10))
        .await;
    let last = given(&renews(&server, &phone, &renewed.token, "day 30").await);
    assert_eq!(last.expires_in, 10 * 60);
    assert!(is_in(&server, &phone, &last.token, "still").await);
    server.clock.advance(Duration::from_mins(10)).await;
    assert!(!is_signed_in(&server, &first).await);
    assert!(!is_in(&server, &phone, &last.token, "over").await);
    assert_ne!(
        renews(&server, &phone, &last.token, "after").await.status,
        200
    );
}

/// Its own device ends one address alone, whichever of its sessions it asks with, or all with the
/// first one.
#[tokio::test]
async fn its_own_device_ends_one_or_all() {
    const REVOKE: &str = "/api/auth/clients/revoke";
    let server = Server::unscripted().await;
    let (first, phone) = (server.sign_in().await, Phone::new());
    let mut all = Vec::new();
    for name in ["one", "two", "three", "four"] {
        all.push(gets(&server, &first, &phone, name).await);
    }
    let of = |one: &Given| Some(json!({ "sessionId": one.id }));
    assert_eq!(
        ends(&server, &first, &all[0].id).await.body,
        "{\"revoked\":true}"
    );
    let by_itself = asks(
        &server,
        &phone,
        &all[1].token,
        "itself",
        REVOKE,
        of(&all[1]),
    )
    .await;
    assert_eq!(read(&by_itself)["revoked"], true);
    let by_another = asks(
        &server,
        &phone,
        &all[3].token,
        "another",
        REVOKE,
        of(&all[2]),
    )
    .await;
    assert_eq!(read(&by_another)["revoked"], true);
    for (at, one) in all.iter().enumerate() {
        let is_left = is_in(&server, &phone, &one.token, &format!("left {at}")).await;
        assert_eq!(is_left, at == 3);
    }
    assert!(is_signed_in(&server, &first).await);
    // The first one has nobody to end it but them.
    assert_ne!(ends(&server, &first, &first.id).await.status, 200);
    let body = Some(json!({ "sessionId": first.id }));
    let last = asks(&server, &phone, &all[3].token, "all", REVOKE, body).await;
    assert_eq!(read(&last)["revoked"], true);
    assert!(!is_signed_in(&server, &first).await);
    assert!(!is_in(&server, &phone, &all[3].token, "none").await);
}

#[tokio::test]
async fn whoever_else_ends_one_ends_the_device() {
    let server = Server::unscripted().await;
    let (person, first) = (server.sign_in().await, server.sign_in().await);
    let phone = Phone::new();
    let (one, two) = (
        gets(&server, &first, &phone, "one").await,
        gets(&server, &first, &phone, "two").await,
    );
    assert_eq!(
        ends(&server, &person, &one.id).await.body,
        "{\"revoked\":true}"
    );
    assert!(!is_signed_in(&server, &first).await);
    assert!(!is_in(&server, &phone, &two.token, "two is over").await);
    assert!(is_signed_in(&server, &person).await);
}

#[tokio::test]
async fn revoking_all_others_leaves_the_first_one_of_the_device_that_asks() {
    let server = Server::unscripted().await;
    let (person, first) = (server.sign_in().await, server.sign_in().await);
    let phone = Phone::new();
    let one = gets(&server, &first, &phone, "one").await;
    let path = "/api/auth/clients/revoke-others";
    let asked = asks(&server, &phone, &one.token, "others", path, Some(json!({}))).await;
    assert_eq!(read(&asked)["revokedCount"], 1);
    assert!(!is_signed_in(&server, &person).await);
    assert!(is_signed_in(&server, &first).await);
    assert!(is_in(&server, &phone, &one.token, "still").await);

    // And the other way round.
    let person = server.sign_in().await;
    let shown = [("cookie", first.cookie.as_str())];
    let asked = server.send(post(path, &json!({}), &shown)).await;
    assert_eq!(read(&asked)["revokedCount"], 1);
    assert!(!is_signed_in(&server, &person).await);
    assert!(is_in(&server, &phone, &one.token, "still in").await);
}

/// Changes the row of a session as `change` says.
async fn changed(server: &Server, id: &str, change: &str) {
    let sql = format!("UPDATE auth_sessions SET {change} WHERE session_id = ?1");
    let id = id.to_owned();
    let changed = server
        .store
        .write(move |tx| -> Result<_, talia_store::Error> { Ok(tx.execute(&sql, [id])?) })
        .await;
    assert_eq!(changed.unwrap(), 1);
}

#[tokio::test]
async fn it_may_do_what_it_was_asked_for_as_far_as_the_first_one_still_may() {
    let server = Server::unscripted().await;
    let (first, phone) = (server.sign_in().await, Phone::new());
    let asked = async |scopes: Value| {
        let body = json!({ "ownKeyThumbprint": phone.thumbprint(), "scopes": scopes });
        let made = read(&code(&server, &first, body).await);
        made["credential"].as_str().unwrap().to_owned()
    };
    let code = asked(json!(["orchestration:read"])).await;
    let proof = phone.proof(&server, "one", TOKEN, None);
    let one = given(&exchange(&server, &code, Some(proof)).await);
    assert_eq!(one.scope, "orchestration:read");

    let code = asked(json!(["orchestration:read", "access:write"])).await;
    let only = r#"scopes = '["orchestration:read"]'"#;
    changed(&server, &first.id, only).await;
    let proof = phone.proof(&server, "less", TOKEN, None);
    let less = given(&exchange(&server, &code, Some(proof)).await);
    assert_eq!(less.scope, "orchestration:read");
}

/// The device was let in anew since. That one of before is over says nothing of the device.
#[tokio::test]
async fn who_ends_one_that_is_over_does_not_end_the_device() {
    let server = Server::unscripted().await;
    let (person, before, now) = (
        server.sign_in().await,
        server.sign_in().await,
        server.sign_in().await,
    );
    let phone = Phone::new();
    let old = gets(&server, &before, &phone, "old").await;
    assert_eq!(ends(&server, &person, &before.id).await.status, 200);
    let paired = renewing(&server, &phone).await;
    assert!(is_in(&server, &phone, &paired, "paired").await);
    for by in [&now, &person] {
        let asked = ends(&server, by, &old.id).await;
        assert_eq!(asked.body, "{\"revoked\":false}");
        assert!(is_in(&server, &phone, &paired, &format!("after {}", by.id)).await);
    }
}

/// Also while the one of before is still good, once the new one has shown that it has the key.
#[tokio::test]
async fn a_device_that_was_let_in_anew_ends_one_of_before_alone() {
    let server = Server::unscripted().await;
    let (before, now) = (server.sign_in().await, server.sign_in().await);
    let phone = Phone::new();
    let old = gets(&server, &before, &phone, "old").await;
    let new = gets(&server, &now, &phone, "new").await;
    let paired = renewing(&server, &phone).await;
    let asked = ends(&server, &now, &old.id).await;
    assert_eq!(asked.body, "{\"revoked\":true}");
    assert!(!is_in(&server, &phone, &old.token, "old one").await);
    assert!(is_in(&server, &phone, &new.token, "new one").await);
    assert!(is_in(&server, &phone, &paired, "paired").await);
    assert!(is_signed_in(&server, &before).await);
}

#[tokio::test]
async fn it_ends_however_the_first_one_does() {
    // Another sign-in in the same browser takes its place.
    let server = Server::unscripted().await;
    let (first, phone) = (server.sign_in().await, Phone::new());
    let one = gets(&server, &first, &phone, "one").await;
    let body = json!({ "credential": server.code().await });
    let shown = [("cookie", first.cookie.as_str())];
    let again = post("/api/auth/browser-session", &body, &shown);
    assert_eq!(server.send(again).await.status, 200);
    assert!(!is_in(&server, &phone, &one.token, "replaced").await);

    // The desktop app signs in once more.
    let server = Server::start_with(None, &app()).await;
    let sign_in = async || {
        let said = read(&exchange(&server, "what-the-app-made-up", None).await);
        let token = said["access_token"].as_str().unwrap().to_owned();
        let bearer = format!("Bearer {token}");
        let shown = [("authorization", bearer.as_str())];
        let own = json!({ "ownKeyThumbprint": phone.thumbprint() });
        let made = server.send(post("/api/auth/pairing-token", &own, &shown));
        read(&made.await)["credential"].as_str().unwrap().to_owned()
    };
    let code = sign_in().await;
    let proof = phone.proof(&server, "of the app", TOKEN, None);
    let one = given(&exchange(&server, &code, Some(proof)).await);
    assert!(is_in(&server, &phone, &one.token, "before").await);
    sign_in().await;
    assert!(!is_in(&server, &phone, &one.token, "after").await);

    // The key of the first one is not trusted any more: what it gave to another key ends too.
    let server = Server::unscripted().await;
    let (person, other) = (server.sign_in().await, Phone::called("another key"));
    let first = renewing(&server, &phone).await;
    let own = json!({ "ownKeyThumbprint": other.thumbprint() });
    let path = "/api/auth/pairing-token";
    let made = read(&asks(&server, &phone, &first, "for it", path, Some(own)).await);
    let code = made["credential"].as_str().unwrap();
    let proof = other.proof(&server, "of the other", TOKEN, None);
    let one = given(&exchange(&server, code, Some(proof)).await);
    let body = json!({ "proofKeyThumbprint": phone.thumbprint() });
    let shown = [("cookie", person.cookie.as_str())];
    let revoked = post("/api/auth/connect-devices/revoke", &body, &shown);
    assert_eq!(read(&server.send(revoked).await)["revoked"], true);
    assert!(!is_in(&server, &other, &one.token, "with the key").await);
}

/// Nobody of the account vouched for it, though it is bound to a key.
#[tokio::test]
async fn it_does_not_count_at_the_port_for_the_devices_of_the_account() {
    let server = Server::unscripted().await;
    let (first, phone) = (server.sign_in().await, Phone::new());
    let signed = |id: &str| phone.proof(&server, id, TOKEN, None);
    let code = own_code(&server, &first, &phone).await;
    let sent = exchanging(&code, Some(signed("home")));
    is_elsewhere(&at_home(&server, sent).await, "the code");
    // It was read on the way there, so it is used up.
    let again = exchange(&server, &code, Some(signed("again"))).await;
    assert_eq!(again.status, 401, "{}", again.body);

    let one = gets(&server, &first, &phone, "one").await;
    let opened = socket(&server, &phone, &one.token, "socket").await;
    is_elsewhere(&at_home(&server, opened).await, "the session");
    let renewal = crate::outage::asks(&one.token, &signed("renewal"), false);
    is_elsewhere(&at_home(&server, renewal).await, "its renewal");
    // Elsewhere it is as good as before.
    assert!(is_in(&server, &phone, &one.token, "still").await);
    let renewed = renews(&server, &phone, &one.token, "elsewhere").await;
    assert_eq!(renewed.status, 200, "{}", renewed.body);
}

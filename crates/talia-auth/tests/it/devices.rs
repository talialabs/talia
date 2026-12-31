//! What the recordings do not show of the devices of Talia Connect: their
//! sockets, which outlive their short sessions, and an approval by somebody
//! who loses the right to it in the middle.

use std::convert::Infallible;
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::http::Request;
use futures_util::stream;
use serde_json::{Value, json};
use talia_auth::{ConnectDevice, Connection};

use crate::proofs::{Phone, exchange};
use crate::support::{Answer, Server, SignedIn, get_with, post};

const TOKEN: (&str, &str) = ("POST", "/oauth/token");

/// The phone asks for a session with a code the account service got it.
async fn asks(server: &Server, phone: &Phone, id: &str, ask: bool) -> Answer {
    let key = phone.thumbprint();
    let device = ConnectDevice {
        key: &key,
        label: "Talia Connect",
        ask,
        link: "a link",
    };
    let code = server.connect.connect_code(device).await.unwrap();
    let proof = phone.proof(server, id, TOKEN, None);
    exchange(server, &code.credential, Some(proof)).await
}

/// The id of the session the phone got.
pub async fn gets_in(server: &Server, phone: &Phone, id: &str) -> String {
    let (id, _) = gets_in_with(server, phone, id).await;
    id
}

/// The session the phone got, and its token.
pub async fn gets_in_with(server: &Server, phone: &Phone, id: &str) -> (String, String) {
    let answer = asks(server, phone, id, false).await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    let answer: Value = serde_json::from_str(&answer.body).unwrap();
    let token = answer["access_token"].as_str().unwrap();
    let id = format!("who-{id}");
    let proof = phone.proof(server, &id, ("GET", "/api/auth/session"), Some(token));
    let authorization = format!("DPoP {token}");
    let shown = [("authorization", authorization.as_str()), ("dpop", &proof)];
    let me = server.who_is(&shown).await;
    (
        me["sessionId"].as_str().unwrap().to_owned(),
        token.to_owned(),
    )
}

/// Changes the row of one session, as no request does.
pub async fn changed(server: &Server, session: &str, change: &'static str) {
    let id = session.to_owned();
    let changed = server
        .store
        .write(move |tx| -> Result<_, talia_store::Error> {
            let sql = format!("UPDATE auth_sessions SET {change} WHERE session_id = ?1");
            Ok(tx.execute(&sql, [id])?)
        })
        .await;
    assert_eq!(changed.unwrap(), 1);
}

pub async fn minutes(server: &Server, minutes: u64) {
    server.settled().await;
    let time = Duration::from_secs(60 * minutes);
    server.clock.advance(time).await;
    server.settled().await;
}

/// The socket's task has looked at the rows and waits.
pub async fn watched(server: &Server) {
    all_watched(server, 1).await;
}

/// The same of so many sockets.
pub async fn all_watched(server: &Server, sockets: usize) {
    let waits = async {
        while server.clock.sleepers() < sockets {
            server.settled().await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), waits)
        .await
        .expect("nobody watches the socket");
}

/// Only a failing test waits this long.
pub async fn ends(socket: &Connection) {
    tokio::time::timeout(Duration::from_secs(10), socket.ended.cancelled())
        .await
        .expect("the socket stayed open");
}

/// The same of a socket that ends by the time. It may have looked just before the time was moved, and
/// looks again half a minute later.
pub async fn runs_out(server: &Server, socket: &Connection) {
    let ends = async {
        while !socket.ended.is_cancelled() {
            server.clock.advance(Duration::from_secs(5)).await;
            server.settled().await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), ends)
        .await
        .expect("the socket stayed open");
}

pub async fn revoke(server: &Server, by: &SignedIn, session: &str) {
    let body = json!({ "sessionId": session });
    let request = post("/api/auth/clients/revoke", &body, &[("cookie", &by.cookie)]);
    assert_eq!(server.send(request).await.body, "{\"revoked\":true}");
}

#[tokio::test]
async fn a_device_that_signs_in_again_keeps_its_socket() {
    let server = Server::unscripted().await;
    let phone = Phone::new();
    let first = gets_in(&server, &phone, "first").await;
    let socket = server.sessions.connected(&Server::session(&first)).await;
    watched(&server).await;

    minutes(&server, 55).await;
    let second = gets_in(&server, &phone, "second").await;
    assert_ne!(first, second);
    minutes(&server, 10).await;
    watched(&server).await;
    assert!(!socket.ended.is_cancelled(), "the first session is over");

    // Nobody signed in again this time.
    minutes(&server, 50).await;
    runs_out(&server, &socket).await;
}

#[tokio::test]
async fn a_socket_ends_with_any_session_it_went_by() {
    let server = Server::unscripted().await;
    let owner = server.sign_in().await;
    let phone = Phone::new();
    let first = gets_in(&server, &phone, "first").await;
    let socket = server.sessions.connected(&Server::session(&first)).await;
    watched(&server).await;
    minutes(&server, 55).await;
    let second = gets_in(&server, &phone, "second").await;
    minutes(&server, 10).await;
    watched(&server).await;
    assert!(!socket.ended.is_cancelled());
    revoke(&server, &owner, &second).await;
    ends(&socket).await;
}

#[tokio::test]
async fn a_socket_does_not_go_on_with_somebody_else_or_with_fewer_rights() {
    for change in ["subject = 'another'", "scopes = '[\"orchestration:read\"]'"] {
        let server = Server::unscripted().await;
        let phone = Phone::new();
        let first = gets_in(&server, &phone, "first").await;
        let socket = server.sessions.connected(&Server::session(&first)).await;
        watched(&server).await;
        minutes(&server, 55).await;
        let second = gets_in(&server, &phone, "second").await;
        changed(&server, &second, change).await;
        assert!(!socket.ended.is_cancelled(), "{change}");
        minutes(&server, 10).await;
        runs_out(&server, &socket).await;
    }
}

/// The session it was opened with is over by then, and still counts.
#[tokio::test]
async fn a_device_ends_the_socket_of_its_session_before() {
    for path in [
        "/api/auth/clients/revoke",
        "/api/auth/clients/revoke-others",
    ] {
        let server = Server::unscripted().await;
        let phone = Phone::new();
        let first = gets_in(&server, &phone, "first").await;
        let socket = server.sessions.connected(&Server::session(&first)).await;
        watched(&server).await;
        minutes(&server, 55).await;
        let (second, token) = gets_in_with(&server, &phone, "second").await;
        let all = "scopes = json_insert(scopes, '$[#]', 'access:write')";
        changed(&server, &second, all).await;
        minutes(&server, 10).await;
        watched(&server).await;
        assert!(!socket.ended.is_cancelled(), "{path}");

        let proof = phone.proof(&server, "ends", ("POST", path), Some(&token));
        let authorization = format!("DPoP {token}");
        let shown = [("authorization", authorization.as_str()), ("dpop", &proof)];
        let request = post(path, &json!({ "sessionId": first }), &shown);
        let answer = server.send(request).await;
        assert_eq!(answer.status, 200, "{path}: {}", answer.body);
        ends(&socket).await;
    }
}

#[tokio::test]
async fn a_revoked_device_loses_its_socket_also_after_it_signed_in_again() {
    let server = Server::unscripted().await;
    let owner = server.sign_in().await;
    let phone = Phone::new();
    let first = gets_in(&server, &phone, "first").await;
    let socket = server.sessions.connected(&Server::session(&first)).await;
    watched(&server).await;
    gets_in(&server, &phone, "second").await;
    let body = json!({ "proofKeyThumbprint": phone.thumbprint() });
    let path = "/api/auth/connect-devices/revoke";
    let answer = server.send(post(path, &body, &[("cookie", &owner.cookie)]));
    assert_eq!(answer.await.body, "{\"revoked\":true}");
    ends(&socket).await;
}

/// The right to approve is looked at when the request comes, and the body can
/// come much later.
#[tokio::test]
async fn whoever_is_revoked_in_the_middle_approves_nothing() {
    let server = Server::unscripted().await;
    let (owner, other) = (server.sign_in().await, server.sign_in().await);
    let phone = Phone::new();
    assert_eq!(asks(&server, &phone, "first", true).await.status, 403);
    let waiting: String = server
        .store
        .write(|tx| -> Result<_, talia_store::Error> {
            let sql = "SELECT id FROM auth_pairing_links WHERE requires_connect_approval = 1";
            Ok(tx.query_row(sql, [], |row| row.get(0))?)
        })
        .await
        .unwrap();

    let path = "/api/auth/connect-devices/approve";
    let body = json!({ "pairingLinkId": waiting });
    let text = Bytes::from(body.to_string());
    let (release, held) = tokio::sync::oneshot::channel::<()>();
    let (begun, reading) = tokio::sync::oneshot::channel::<()>();
    let late = stream::once(async move {
        let _ = begun.send(());
        let _ = held.await;
        Ok::<_, Infallible>(text)
    });
    let request = Request::post(path)
        .header("content-type", "application/json")
        .header("cookie", &other.cookie)
        .body(Body::from_stream(late));
    let approves = server.send(request.unwrap());
    let revokes = async {
        reading.await.unwrap();
        revoke(&server, &owner, &other.id).await;
        release.send(()).unwrap();
    };
    let (answer, ()) = tokio::join!(approves, revokes);
    assert_eq!(answer.status, 401, "{}", answer.body);
    assert_eq!(asks(&server, &phone, "again", true).await.status, 403);

    let request = post(path, &body, &[("cookie", &owner.cookie)]);
    assert_eq!(server.send(request).await.body, "{\"approved\":true}");
    assert_eq!(asks(&server, &phone, "at last", true).await.status, 200);
    let mine = get_with("/api/auth/session", &[("cookie", &owner.cookie)]);
    assert_eq!(server.send(mine).await.status, 200);
}

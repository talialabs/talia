//! What ends an open socket.

use std::time::Duration;

use serde_json::json;
use talia_auth::Connection;

use crate::support::{Server, SignedIn, post};

const DAY: Duration = Duration::from_hours(24);

async fn revoke(server: &Server, by: &SignedIn, who: &SignedIn) {
    let body = json!({ "sessionId": who.id });
    let request = post("/api/auth/clients/revoke", &body, &[("cookie", &by.cookie)]);
    let answer = server.send(request).await;
    assert_eq!(answer.body, "{\"revoked\":true}");
}

async fn open(server: &Server, who: &SignedIn) -> Connection {
    let connection = server.sessions.connected(&Server::session(&who.id)).await;
    server.settled().await;
    assert!(!connection.ended.is_cancelled());
    connection
}

/// Only a failing test waits this long.
async fn ends(connection: &Connection) {
    tokio::time::timeout(Duration::from_secs(10), connection.ended.cancelled())
        .await
        .expect("the socket stayed open");
}

#[tokio::test]
async fn revoking_a_client_ends_its_sockets_and_no_others() {
    let server = Server::unscripted().await;
    let (owner, guest) = (server.sign_in().await, server.sign_in().await);
    let mine = open(&server, &owner).await;
    let (first, second) = (open(&server, &guest).await, open(&server, &guest).await);
    revoke(&server, &owner, &guest).await;
    ends(&first).await;
    ends(&second).await;
    server.settled().await;
    assert!(!mine.ended.is_cancelled());

    // Nor does it come back, with the ticket it still has or the cookie.
    assert_eq!(server.upgrade("", &[("cookie", &guest.cookie)]).await, 401);
}

#[tokio::test]
async fn revoking_all_others_ends_their_sockets() {
    let server = Server::unscripted().await;
    let (owner, guest) = (server.sign_in().await, server.sign_in().await);
    let (mine, theirs) = (open(&server, &owner).await, open(&server, &guest).await);
    let path = "/api/auth/clients/revoke-others";
    let answer = server.send(post(path, &json!({}), &[("cookie", &owner.cookie)]));
    assert_eq!(answer.await.body, "{\"revokedCount\":1}");
    ends(&theirs).await;
    server.settled().await;
    assert!(!mine.ended.is_cancelled());
}

#[tokio::test]
async fn a_session_replaced_in_its_browser_ends_its_sockets() {
    let server = Server::unscripted().await;
    let before = server.sign_in().await;
    let socket = open(&server, &before).await;
    let body = json!({ "credential": server.code().await });
    let request = post(
        "/api/auth/browser-session",
        &body,
        &[("cookie", &before.cookie)],
    );
    assert_eq!(server.send(request).await.status, 200);
    ends(&socket).await;
}

/// The upgrade is answered after `connected`, so a long write, such as the
/// rewrite of a database, must not hold it up.
#[tokio::test]
async fn a_socket_opens_while_a_long_write_goes_on() {
    let server = Server::unscripted().await;
    let who = server.sign_in().await;
    let (release, held) = std::sync::mpsc::channel::<()>();
    let long = server
        .store
        .exclusive(move |_| -> Result<(), talia_store::Error> {
            let _ = held.recv();
            Ok(())
        });
    let session = Server::session(&who.id);
    let limit = Duration::from_secs(10);
    let connection = tokio::time::timeout(limit, server.sessions.connected(&session)).await;
    let connection = connection.expect("the socket waited for the write");
    release.send(()).unwrap();
    long.await.unwrap();
    server.settled().await;
    assert!(last_connected(&server, &who).await.is_some());
    drop(connection);
}

#[tokio::test]
async fn an_expiring_session_ends_its_sockets() {
    let server = Server::unscripted().await;
    let who = server.sign_in().await;
    let socket = open(&server, &who).await;
    while server.clock.sleepers() == 0 {
        server.settled().await;
    }
    server.clock.advance(29 * DAY).await;
    server.settled().await;
    assert!(!socket.ended.is_cancelled());
    server.clock.advance(DAY).await;
    ends(&socket).await;
}

/// The session was good when the socket asked, and is over before it opened.
#[tokio::test]
async fn a_socket_that_opens_too_late_ends_at_once() {
    let server = Server::unscripted().await;
    let (owner, guest) = (server.sign_in().await, server.sign_in().await);
    revoke(&server, &owner, &guest).await;
    ends(&server.sessions.connected(&Server::session(&guest.id)).await).await;
}

/// What ends the open streams of a linked environment. Not being a socket, it
/// does not show its client as connected.
#[tokio::test]
async fn the_end_of_a_session_can_be_waited_for() {
    let server = Server::unscripted().await;
    let (owner, guest) = (server.sign_in().await, server.sign_in().await);
    let mut ended = std::pin::pin!(server.links.ended(&guest.id));
    let still = tokio::select! {
        () = &mut ended => false,
        () = server.settled() => true,
    };
    assert!(still);
    revoke(&server, &owner, &guest).await;
    let limit = Duration::from_secs(10);
    let waited = tokio::time::timeout(limit, ended).await;
    waited.expect("a revoked session has ended");
    let late = tokio::time::timeout(limit, server.links.ended(&guest.id)).await;
    late.expect("it had ended before");
}

#[tokio::test]
async fn a_closed_socket_leaves_no_watch_behind() {
    let server = Server::unscripted().await;
    let who = server.sign_in().await;
    let socket = open(&server, &who).await;
    while server.clock.sleepers() == 0 {
        server.settled().await;
    }
    drop(socket);
    while server.clock.sleepers() > 0 {
        server.settled().await;
    }
}

async fn last_connected(server: &Server, who: &SignedIn) -> Option<String> {
    let id = who.id.clone();
    server
        .store
        .write(move |tx| -> Result<_, talia_store::Error> {
            let sql = "SELECT last_connected_at FROM auth_sessions WHERE session_id = ?1";
            Ok(tx.query_row(sql, [id], |row| row.get(0))?)
        })
        .await
        .unwrap()
}

#[tokio::test]
async fn what_is_only_watched_ends_too_and_marks_no_client_connected() {
    let server = Server::unscripted().await;
    let (owner, guest) = (server.sign_in().await, server.sign_in().await);
    let watched = server.sessions.watched(&Server::session(&guest.id)).await;
    server.settled().await;
    assert_eq!(last_connected(&server, &guest).await, None);
    revoke(&server, &owner, &guest).await;
    ends(&watched).await;
}

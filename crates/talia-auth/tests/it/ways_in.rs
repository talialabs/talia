//! Ways in that must fail, and what must not leak. Most are in the recordings
//! (`refused-credentials`, `origins`, `tickets`, `pairing-codes`); here is what
//! a recording cannot show.

use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::http::Request;
use serde_json::{Value, json};
use talia_contracts::AuthEnvironmentScope as Scope;
use tracing_subscriber::fmt::MakeWriter;

use crate::support::{Server, get_with, post};

#[tokio::test]
async fn nobody_gets_in_before_the_server_started() {
    let server = Server::assembled(None).await;
    for request in [
        get_with("/api/auth/session", &[("authorization", "Bearer x")]),
        get_with("/probe/rpc?wsTicket=x", &[]),
        get_with("/probe/media", &[]),
        post(
            "/api/auth/browser-session",
            &json!({ "credential": "x" }),
            &[],
        ),
        post("/api/auth/websocket-ticket", &json!({}), &[]),
        post("/api/auth/clients/revoke-others", &json!({}), &[]),
    ] {
        let path = request.uri().clone();
        let answer = server.send(request).await;
        assert_eq!(answer.status, 500, "{path} {}", answer.body);
    }
    assert!(
        server
            .pairing
            .pairing_url("http://localhost")
            .await
            .is_err()
    );
    let socket = server.sessions.connected(&Server::session("x")).await;
    assert!(socket.ended.is_cancelled());
}

#[tokio::test]
async fn a_code_used_by_many_at_once_lets_one_in() {
    let server = Server::unscripted().await;
    let body = json!({ "credential": server.code().await });
    let tries = (0..20).map(|_| server.send(post("/api/auth/browser-session", &body, &[])));
    let answers = futures_util::future::join_all(tries).await;
    let count = |status| answers.iter().filter(|one| one.status == status).count();
    assert_eq!((count(200), count(401)), (1, 19));
}

/// A tab of another site can make the browser send the cookie, not read the
/// answer: so nothing may happen.
#[tokio::test]
async fn another_site_cannot_use_the_cookie() {
    let server = Server::unscripted().await;
    let (owner, guest) = (server.sign_in().await, server.sign_in().await);
    let foreign = [
        ("cookie", owner.cookie.as_str()),
        ("origin", "https://evil.example"),
    ];
    let body = json!({ "sessionId": guest.id });
    let request = post("/api/auth/clients/revoke", &body, &foreign);
    assert_eq!(server.send(request).await.status, 401);
    assert_eq!(server.upgrade("", &foreign).await, 401);
    let still = server.who_is(&[("cookie", &guest.cookie)]).await;
    assert_eq!(still["authenticated"], true);
}

#[tokio::test]
async fn a_ticket_is_only_good_for_its_five_minutes_and_its_route() {
    let server = Server::unscripted().await;
    let who = server.sign_in().await;
    let (rpc, media) = (
        server.ticket(&who, "rpc").await,
        server.ticket(&who, "media").await,
    );
    assert_eq!(server.upgrade(&format!("wsTicket={rpc}"), &[]).await, 200);
    assert_eq!(server.upgrade(&format!("wsTicket={media}"), &[]).await, 401);
    // Nor is it a session, wherever it is put; nor a session a ticket.
    let bearer = format!("Bearer {rpc}");
    assert_eq!(server.upgrade("", &[("authorization", &bearer)]).await, 401);
    let session = format!("wsTicket={}", who.token());
    assert_eq!(server.upgrade(&session, &[]).await, 401);
    // A bad ticket is not made up for by a good cookie.
    let cookie = [("cookie", who.cookie.as_str())];
    assert_eq!(server.upgrade("wsTicket=x", &cookie).await, 401);
    server.clock.advance(Duration::from_mins(5)).await;
    assert_eq!(server.upgrade(&format!("wsTicket={rpc}"), &[]).await, 401);
}

/// The key decides, not what the token says about itself.
#[tokio::test]
async fn a_token_of_another_server_is_refused() {
    let (one, two) = (Server::unscripted().await, Server::unscripted().await);
    let who = one.sign_in().await;
    // The same session id exists on both.
    assert_eq!(two.sign_in().await.id, who.id);
    let mut token = who.token().to_owned();
    let last = if token.ends_with('A') { 'E' } else { 'A' };
    token.pop();
    token.push(last);
    let bearer = format!("Bearer {token}");
    let me = two.who_is(&[("authorization", &bearer)]).await;
    assert_eq!(me["authenticated"], false);
}

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for Log {
    type Writer = Self;
    fn make_writer(&'a self) -> Self {
        self.clone()
    }
}

#[tokio::test]
async fn no_secret_reaches_the_log_or_a_refusal() {
    let log = Log::default();
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .with_writer(log.clone())
        .init();
    let server = Server::unscripted().await;
    let used = server.code().await;
    let credential = |code: &str| json!({ "credential": code });
    let path = "/api/auth/browser-session";
    server.send(post(path, &credential(&used), &[])).await;
    let (owner, guest) = (server.sign_in().await, server.sign_in().await);
    let ticket = server.ticket(&guest, "rpc").await;
    let body = json!({ "sessionId": guest.id });
    let revoke = post(
        "/api/auth/clients/revoke",
        &body,
        &[("cookie", &owner.cookie)],
    );
    assert_eq!(server.send(revoke).await.status, 200);
    let unused = server.code().await;
    let tampered = format!("{}x", owner.token());

    // Now everything is refused, one way or another.
    let bearer = guest.bearer();
    let form = |code: &str| {
        let form = format!(
            "grant_type=urn:ietf:params:oauth:grant-type:token-exchange&subject_token={code}\
             &subject_token_type=urn:t3:params:oauth:token-type:environment-bootstrap\
             &requested_token_type=urn:ietf:params:oauth:token-type:access_token"
        );
        Request::post("/oauth/token")
            .header("content-type", "application/x-www-form-urlencoded")
            .header("dpop", "a-proof")
            .body(Body::from(form))
            .unwrap()
    };
    let refused = [
        post(path, &credential(&used), &[]),
        post(path, &credential(&format!("{unused}-wrong")), &[]),
        post(path, &json!({ "credential": [unused] }), &[]),
        form(&unused),
        form(&used),
        get_with("/probe/rpc", &[("authorization", &bearer)]),
        get_with(
            "/probe/rpc",
            &[("authorization", &format!("Bearer {tampered}"))],
        ),
        get_with(
            "/probe/rpc",
            &[("authorization", &format!("DPoP {}", owner.token()))],
        ),
        get_with(&format!("/probe/rpc?wsTicket={ticket}"), &[]),
        get_with(&format!("/probe/media?wsTicket={ticket}x"), &[]),
        get_with(
            "/probe/rpc",
            &[
                ("cookie", &owner.cookie),
                ("origin", "https://evil.example"),
            ],
        ),
    ];
    let mut said = String::new();
    for request in refused {
        let what = format!("{} {}", request.method(), request.uri());
        let answer = server.send(request).await;
        assert!(
            (400..500).contains(&answer.status),
            "{what} {}",
            answer.body
        );
        said += &format!("{:?} {}\n", answer.headers, answer.body);
    }
    server.settled().await;
    let logged = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    assert!(logged.contains("Rejected authenticated session credential."));
    let key = "talia-auth recordings, not a key";
    let secrets = [&used, &unused, &ticket, key, owner.token(), guest.token()];
    for secret in secrets {
        // A token's signature alone would do as well.
        for part in secret.split('.') {
            assert!(!logged.contains(part), "{part} is in the log");
            assert!(!said.contains(part), "{part} is in an answer");
        }
    }
}

/// What talia leaves out says so, and changes nothing.
#[tokio::test]
async fn what_is_left_out_is_refused() {
    let server = Server::unscripted().await;
    let who = server.sign_in().await;
    let cookie = [("cookie", who.cookie.as_str())];
    for (path, body, reason) in [
        (
            "/api/auth/connect-devices/approve",
            json!({ "pairingLinkId": "x" }),
            "connect_device_approve_failed",
        ),
        (
            "/api/auth/pairing-token",
            json!({ "access": "read-only" }),
            "pairing_credential_issuance_failed",
        ),
    ] {
        let stranger = server.send(post(path, &body, &[])).await;
        assert_eq!(stranger.status, 401);
        let answer = server.send(post(path, &body, &cookie)).await;
        assert_eq!(answer.status, 500);
        assert!(answer.body.contains(reason), "{}", answer.body);
    }
}

/// What a route is refused with says what is needed, and the older permission
/// that covers it.
#[tokio::test]
async fn a_route_refused_for_a_missing_scope_names_it() {
    let server = Server::unscripted().await;
    let owner = server.sign_in().await;
    let cookie = [("cookie", owner.cookie.as_str())];
    let limited = json!({ "scopes": ["orchestration:operate"] });
    let issued = server
        .send(post("/api/auth/pairing-token", &limited, &cookie))
        .await;
    let issued: Value = serde_json::from_str(&issued.body).unwrap();
    let credential = json!({ "credential": issued["credential"] });
    let signed = server
        .send(post("/api/auth/browser-session", &credential, &[]))
        .await;
    assert_eq!(signed.status, 200, "{}", signed.body);
    let theirs = signed.headers["set-cookie"].to_str().unwrap();
    let theirs = theirs.split(';').next().unwrap();
    let (parts, _) = get_with("/", &[("cookie", theirs)]).into_parts();
    let may = server
        .sessions
        .authenticate_for(&parts, Scope::OrchestrationOperate);
    assert!(may.await.is_ok());
    let refused = server
        .sessions
        .authenticate_for(&parts, Scope::FilesystemRead);
    let refused = refused.await.unwrap_err();
    assert_eq!(refused.status(), 403);
    let body = axum::body::to_bytes(refused.into_body(), usize::MAX).await;
    let body: Value = serde_json::from_slice(&body.unwrap()).unwrap();
    assert_eq!(body["_tag"], "EnvironmentScopeRequiredError");
    assert_eq!(body["requiredScope"], "orchestration:read");
    assert_eq!(body["requiredPermission"], "filesystem:read");
}

/// `Debug` of what other crates hold must not have a credential in it either.
#[tokio::test]
async fn a_client_session_does_not_hold_its_ticket() {
    let server = Server::unscripted().await;
    let who = server.sign_in().await;
    let ticket = server.ticket(&who, "rpc").await;
    let request = get_with(&format!("/ws?wsTicket={ticket}&dpop=p&connectionId=7"), &[]);
    let (parts, _) = request.into_parts();
    let session = server
        .sessions
        .authenticate_upgrade(&parts, talia_auth::TicketUse::Rpc)
        .await
        .unwrap();
    let query: Value = serde_json::to_value(&session.query).unwrap();
    assert_eq!(query, json!({ "connectionId": "7" }));
}

/// Anybody can send a bad code or a bad token as often as they like. The log
/// says so, and keeps what else is in it.
#[tokio::test]
async fn a_flood_of_bad_credentials_is_a_line_a_minute() {
    let log = Log::default();
    let written = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(log.clone())
        .finish();
    let _log = tracing::subscriber::set_default(written);
    let server = Server::unscripted().await;
    let form = "grant_type=urn:ietf:params:oauth:grant-type:token-exchange&subject_token=WRONG\
                &subject_token_type=urn:t3:params:oauth:token-type:environment-bootstrap\
                &requested_token_type=urn:ietf:params:oauth:token-type:access_token";
    let told = |what: &str| {
        let bytes = std::mem::take(&mut *log.0.lock().unwrap());
        let text = String::from_utf8(bytes).unwrap();
        let lines = text.lines().filter(|line| line.contains(what));
        lines.map(str::to_owned).collect::<Vec<_>>()
    };
    for _ in 0..200 {
        let wrong = json!({ "credential": "WRONG" });
        let answer = server
            .send(post("/api/auth/browser-session", &wrong, &[]))
            .await;
        assert_eq!(answer.status, 401);
        let exchange = Request::post("/oauth/token")
            .header("content-type", "application/x-www-form-urlencoded")
            .body(Body::from(form))
            .unwrap();
        assert_eq!(server.send(exchange).await.status, 401);
    }
    let lines = told("Refused a pairing code.");
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains(r#"reason="unknown pairing code" count=1"#));
    for _ in 0..200 {
        let bearer = [("authorization", "Bearer wrong")];
        let answer = server.send(get_with("/probe/rpc", &bearer)).await;
        assert_eq!(answer.status, 401);
    }
    let refused = "Rejected authenticated session credential.";
    let lines = told(refused);
    assert_eq!(lines.len(), 1, "{lines:?}");
    server.clock.advance(Duration::from_secs(60)).await;
    let lines = told("count=");
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines.iter().any(|line| line.contains("count=399")));
    assert!(lines.iter().any(|line| line.contains("count=199")));
}

/// What a stranger sends is short; whoever is signed in may send upstream's
/// 1 MiB.
#[tokio::test]
async fn a_strangers_body_is_short() {
    let server = Server::unscripted().await;
    let who = server.sign_in().await;
    let long = "x".repeat(16 * 1024);
    let sign_in = post(
        "/api/auth/browser-session",
        &json!({ "credential": long }),
        &[],
    );
    assert_eq!(server.send(sign_in).await.status, 413);
    let exchange = Request::post("/oauth/token")
        .header("content-type", "application/x-www-form-urlencoded")
        .body(Body::from(format!("subject_token={long}")))
        .unwrap();
    assert_eq!(server.send(exchange).await.status, 413);
    let cookie = [("cookie", who.cookie.as_str())];
    let signed_in = post(
        "/api/auth/pairing-token",
        &json!({ "label": long }),
        &cookie,
    );
    assert_eq!(server.send(signed_in).await.status, 200);
}

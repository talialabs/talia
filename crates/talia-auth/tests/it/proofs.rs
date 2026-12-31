//! What the recordings do not show of bound tokens: a proof looked at twice in
//! one request, one that many requests bring at once, a copied token on the
//! routes that only stand in here, a device paired without a key, and where
//! bound tokens meet the printed link, sockets and the desktop app.

use std::fs::File;
use std::time::{Duration, SystemTime};

use axum::body::Body;
use axum::http::Request;
use axum::http::request::Parts;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use futures_util::future::join_all;
use p256::ecdsa::signature::hazmat::PrehashSigner;
use p256::ecdsa::{Signature, SigningKey};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use talia_auth::{TicketUse, checked_twice};
use talia_prims::DateTimeUtc;

use crate::desktop::app;
use crate::support::{Answer, Server, get_with, post};

const ORIGIN: &str = "http://127.0.0.1:3773";

pub struct Phone(SigningKey);

impl Phone {
    pub fn new() -> Self {
        Self::called("a phone")
    }

    /// Another name, another key.
    pub fn called(name: &str) -> Self {
        Self(SigningKey::from_slice(&Sha256::digest(name)).unwrap())
    }

    fn point(&self) -> (String, String) {
        let point = self.0.verifying_key().to_sec1_point(false);
        let (x, y) = point.as_bytes()[1..].split_at(32);
        (URL_SAFE_NO_PAD.encode(x), URL_SAFE_NO_PAD.encode(y))
    }

    /// What the server calls its key (RFC 7638).
    pub fn thumbprint(&self) -> String {
        let (x, y) = self.point();
        let key = format!(r#"{{"crv":"P-256","kty":"EC","x":"{x}","y":"{y}"}}"#);
        URL_SAFE_NO_PAD.encode(Sha256::digest(key))
    }

    pub fn proof(
        &self,
        server: &Server,
        id: &str,
        line: (&str, &str),
        token: Option<&str>,
    ) -> String {
        let (x, y) = self.point();
        let header = json!({ "typ": "dpop+jwt", "alg": "ES256", "jwk": {
            "kty": "EC", "crv": "P-256",
            "x": x, "y": y,
        }});
        let now = DateTimeUtc::now(&server.clock).millis() / 1000;
        let (method, path) = line;
        let url = format!("{ORIGIN}{path}");
        let mut claims = json!({ "htm": method, "htu": url, "jti": id, "iat": now });
        if let Some(token) = token {
            claims["ath"] = json!(URL_SAFE_NO_PAD.encode(Sha256::digest(token)));
        }
        let part = |value: &Value| URL_SAFE_NO_PAD.encode(value.to_string());
        let signed = format!("{}.{}", part(&header), part(&claims));
        let signature: Signature = self.0.sign_prehash(&Sha256::digest(&signed)).unwrap();
        format!("{signed}.{}", URL_SAFE_NO_PAD.encode(signature.to_bytes()))
    }
}

/// A pairing code redeemed for a token, with `proof` if the device signs.
async fn redeemed(server: &Server, proof: Option<String>) -> Value {
    exchanged(server, &server.code().await, proof).await
}

async fn exchanged(server: &Server, code: &str, proof: Option<String>) -> Value {
    let answer = exchange(server, code, proof).await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    serde_json::from_str(&answer.body).unwrap()
}

pub async fn exchange(server: &Server, code: &str, proof: Option<String>) -> Answer {
    server.send(exchanging(code, proof)).await
}

pub fn exchanging(code: &str, proof: Option<String>) -> Request<Body> {
    let form = format!(
        "grant_type=urn:ietf:params:oauth:grant-type:token-exchange&subject_token={code}\
         &subject_token_type=urn:t3:params:oauth:token-type:environment-bootstrap\
         &requested_token_type=urn:ietf:params:oauth:token-type:access_token"
    );
    let mut request =
        Request::post("/oauth/token").header("content-type", "application/x-www-form-urlencoded");
    if let Some(proof) = proof {
        request = request.header("dpop", proof);
    }
    request.body(Body::from(form)).unwrap()
}

/// A token bound to the phone's key, from the address the server printed.
async fn bound(server: &Server, phone: &Phone) -> String {
    let proof = phone.proof(server, "pair", ("POST", "/oauth/token"), None);
    let answer = redeemed(server, Some(proof)).await;
    assert_eq!(answer["token_type"], "DPoP");
    answer["access_token"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn a_copied_token_opens_nothing_without_the_key() {
    let server = Server::unscripted().await;
    let token = bound(&server, &Phone::new()).await;
    let browser = server.sign_in().await;
    let (cookie_name, _) = browser.cookie.split_once('=').unwrap();
    let cookie = format!("{cookie_name}={token}");
    let bearer = format!("Bearer {token}");
    let scheme = format!("DPoP {token}");
    for shown in [
        ("cookie", cookie.as_str()),
        ("authorization", bearer.as_str()),
        ("authorization", scheme.as_str()),
    ] {
        let me = server.who_is(&[shown]).await;
        assert_eq!(me["authenticated"], false, "{}", shown.0);
        assert_eq!(server.upgrade("", &[shown]).await, 401, "{}", shown.0);
        for path in ["/probe/media", "/probe/mcp"] {
            let answer = server.send(get_with(path, &[shown])).await;
            assert_eq!(answer.status, 401, "{path} {}", shown.0);
        }
        let ticket = post("/api/auth/websocket-ticket", &json!({}), &[shown]);
        assert_eq!(server.send(ticket).await.status, 401, "{}", shown.0);
    }
}

/// What a device paired before keys holds: the same claims as then, no proof.
#[tokio::test]
async fn a_device_paired_without_a_key_stays_signed_in_for_its_thirty_days() {
    let server = Server::unscripted().await;
    let answer = redeemed(&server, None).await;
    assert_eq!(answer["token_type"], "Bearer");
    let token = answer["access_token"].as_str().unwrap().to_owned();
    let claims = URL_SAFE_NO_PAD.decode(token.split('.').next().unwrap());
    let claims: Value = serde_json::from_slice(&claims.unwrap()).unwrap();
    assert!(claims.get("jkt").is_none() && claims.get("rnw").is_none());

    let server = server.restart().await;
    let bearer = format!("Bearer {token}");
    let shown = [("authorization", bearer.as_str())];
    server.clock.advance(Duration::from_hours(29 * 24)).await;
    assert_eq!(server.who_is(&shown).await["authenticated"], true);
    server.clock.advance(Duration::from_hours(2 * 24)).await;
    assert_eq!(server.who_is(&shown).await["authenticated"], false);
}

fn asking(token: &str, proof: &str) -> Parts {
    let request = Request::get("/x")
        .header("host", "127.0.0.1:3773")
        .header("authorization", format!("DPoP {token}"))
        .header("dpop", proof)
        .body(())
        .unwrap();
    request.into_parts().0
}

#[tokio::test]
async fn a_gate_and_its_route_share_one_proof() {
    let server = Server::unscripted().await;
    let phone = Phone::new();
    let token = bound(&server, &phone).await;
    let proof = |id| phone.proof(&server, id, ("GET", "/x"), Some(&token));
    let check = async |parts: &Parts| server.sessions.authenticate(parts).await.is_ok();

    let first = proof("first");
    let mut gated = asking(&token, &first);
    checked_twice(&mut gated.extensions);
    assert!(check(&gated).await);
    assert!(check(&gated).await, "the route behind the gate");

    // Another request with that proof is a replay, gated or not.
    let mut again = asking(&token, &first);
    checked_twice(&mut again.extensions);
    assert!(!check(&again).await);

    // And without a gate a second look is one.
    let direct = asking(&token, &proof("second"));
    assert!(check(&direct).await);
    assert!(!check(&direct).await);
}

#[tokio::test]
async fn one_of_many_requests_with_a_proof_gets_in() {
    let server = Server::unscripted().await;
    let phone = Phone::new();
    let token = bound(&server, &phone).await;
    let proof = phone.proof(&server, "once", ("GET", "/x"), Some(&token));
    let requests: Vec<Parts> = (0..8).map(|_| asking(&token, &proof)).collect();
    let answers = requests
        .iter()
        .map(|parts| server.sessions.authenticate(parts));
    let admitted = join_all(answers)
        .await
        .into_iter()
        .filter(Result::is_ok)
        .count();
    assert_eq!(admitted, 1);
}

/// A token of a phone that renews: paired by the link printed for a tunnel.
pub async fn renewing(server: &Server, phone: &Phone) -> String {
    let url = server.pairing.public_pairing_url(ORIGIN).await.unwrap();
    let code = url.split_once("#token=").unwrap().1;
    let proof = phone.proof(server, "pair", ("POST", "/oauth/token"), None);
    let answer = exchanged(server, code, Some(proof)).await;
    assert_eq!(answer["token_type"], "DPoP");
    answer["access_token"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn the_link_printed_for_a_phone_keeps_it_signed_in() {
    let server = Server::unscripted().await;
    let phone = Phone::new();
    let token = renewing(&server, &phone).await;
    server.clock.advance(Duration::from_hours(29 * 24)).await;
    let form = format!(
        "grant_type=urn:ietf:params:oauth:grant-type:token-exchange&subject_token={token}\
         &subject_token_type=urn:ietf:params:oauth:token-type:access_token\
         &requested_token_type=urn:ietf:params:oauth:token-type:access_token"
    );
    let renewal = Request::post("/oauth/token")
        .header("content-type", "application/x-www-form-urlencoded")
        .header(
            "dpop",
            phone.proof(&server, "renew", ("POST", "/oauth/token"), None),
        );
    let answer = server.send(renewal.body(Body::from(form)).unwrap()).await;
    assert_eq!(answer.status, 200, "{}", answer.body);
}

/// A request of `path` with `token` and a proof of its own.
fn proven(server: &Server, phone: &Phone, id: &str, path: &str, token: &str) -> [String; 2] {
    let proof = phone.proof(server, id, ("GET", path), Some(token));
    [format!("DPoP {token}"), proof]
}

#[tokio::test]
async fn a_socket_of_a_bound_session_ends_when_it_is_revoked() {
    let server = Server::unscripted().await;
    let phone = Phone::new();
    let token = renewing(&server, &phone).await;
    let owner = server.sign_in().await;

    let path = "/api/auth/websocket-ticket/rpc";
    let authorization = format!("DPoP {token}");
    let proof = phone.proof(&server, "ticket", ("POST", path), Some(&token));
    let shown = [("authorization", authorization.as_str()), ("dpop", &proof)];
    let answer = server.send(post(path, &json!({}), &shown)).await;
    let answer: Value = serde_json::from_str(&answer.body).unwrap();
    let ticket = answer["ticket"].as_str().unwrap();

    let proof = phone.proof(&server, "socket", ("GET", "/probe/rpc"), Some(ticket));
    let request = Request::get(format!("/probe/rpc?wsTicket={ticket}"))
        .header("host", "127.0.0.1:3773")
        .header("dpop", proof)
        .body(())
        .unwrap();
    let parts = request.into_parts().0;
    let session = server
        .sessions
        .authenticate_upgrade(&parts, TicketUse::Rpc)
        .await
        .expect("a socket with its proof");
    let socket = server.sessions.connected(&session).await;
    server.settled().await;
    assert!(!socket.ended.is_cancelled());

    let body = json!({ "sessionId": session.session_id });
    let revoke = post(
        "/api/auth/clients/revoke",
        &body,
        &[("cookie", &owner.cookie)],
    );
    assert_eq!(server.send(revoke).await.body, "{\"revoked\":true}");
    // Only a failing test waits this long.
    tokio::time::timeout(Duration::from_secs(10), socket.ended.cancelled())
        .await
        .expect("the socket stayed open");
}

#[tokio::test]
async fn a_desktop_app_with_a_key_leaves_no_earlier_session() {
    let server = Server::start_with(None, &app()).await;
    let phone = Phone::new();
    let sign_in = async |id| {
        let proof = phone.proof(&server, id, ("POST", "/oauth/token"), None);
        let answer = exchanged(&server, "what-the-app-made-up", Some(proof)).await;
        assert_eq!(answer["token_type"], "DPoP");
        answer["access_token"].as_str().unwrap().to_owned()
    };
    let first = sign_in("one").await;
    let second = sign_in("two").await;
    server.settled().await;
    for (id, token, good) in [("a", first, false), ("b", second, true)] {
        let [authorization, proof] = proven(&server, &phone, id, "/api/auth/session", &token);
        let shown = [
            ("authorization", authorization.as_str()),
            ("dpop", proof.as_str()),
        ];
        assert_eq!(server.who_is(&shown).await["authenticated"], good, "{id}");
    }
}

#[tokio::test]
async fn old_markers_go_after_a_proof_without_anybody_waiting() {
    let server = Server::unscripted().await;
    let secrets = server.state().join("secrets");
    let old = secrets.join("dpop-proof-old.bin");
    let file = File::create(&old).unwrap();
    file.set_modified(SystemTime::UNIX_EPOCH).unwrap();

    renewing(&server, &Phone::new()).await;
    tokio::time::timeout(Duration::from_secs(10), async {
        while old.exists() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the old marker stays");

    // Nor does a marker repeat the proof's id, which may be very long.
    let markers: Vec<String> = std::fs::read_dir(&secrets)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.to_string_lossy().contains("dpop-proof-"))
        .map(|path| std::fs::read_to_string(path).unwrap())
        .collect();
    assert_eq!(markers.len(), 1);
    assert!(!markers[0].contains("jti"), "{}", markers[0]);
}

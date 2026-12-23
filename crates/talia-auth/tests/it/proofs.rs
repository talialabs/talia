//! What the recordings do not show of bound tokens: a proof looked at twice in
//! one request, one that many requests bring at once, a copied token on the
//! routes that only stand in here, and a device paired without a key.

use std::time::Duration;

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
use talia_auth::checked_twice;
use talia_prims::DateTimeUtc;

use crate::support::{Server, get_with, post};

const ORIGIN: &str = "http://127.0.0.1:3773";

struct Phone(SigningKey);

impl Phone {
    fn new() -> Self {
        Self(SigningKey::from_slice(&Sha256::digest("a phone")).unwrap())
    }

    fn proof(&self, server: &Server, id: &str, line: (&str, &str), token: Option<&str>) -> String {
        let point = self.0.verifying_key().to_sec1_point(false);
        let (x, y) = point.as_bytes()[1..].split_at(32);
        let header = json!({ "typ": "dpop+jwt", "alg": "ES256", "jwk": {
            "kty": "EC", "crv": "P-256",
            "x": URL_SAFE_NO_PAD.encode(x), "y": URL_SAFE_NO_PAD.encode(y),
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
    let code = server.code().await;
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
    let answer = server.send(request.body(Body::from(form)).unwrap()).await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    serde_json::from_str(&answer.body).unwrap()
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

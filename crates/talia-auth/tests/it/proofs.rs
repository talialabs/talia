//! What the recordings cannot show of bound tokens: a proof looked at twice in
//! one request, and one that many requests bring at once.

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

use crate::support::Server;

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

/// A token bound to the phone's key, from the address the server printed.
async fn bound(server: &Server, phone: &Phone) -> String {
    let code = server.code().await;
    let form = format!(
        "grant_type=urn:ietf:params:oauth:grant-type:token-exchange&subject_token={code}\
         &subject_token_type=urn:t3:params:oauth:token-type:environment-bootstrap\
         &requested_token_type=urn:ietf:params:oauth:token-type:access_token"
    );
    let proof = phone.proof(server, "pair", ("POST", "/oauth/token"), None);
    let request = Request::post("/oauth/token")
        .header("content-type", "application/x-www-form-urlencoded")
        .header("dpop", proof)
        .body(Body::from(form))
        .unwrap();
    let answer = server.send(request).await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    let answer: Value = serde_json::from_str(&answer.body).unwrap();
    assert_eq!(answer["token_type"], "DPoP");
    answer["access_token"].as_str().unwrap().to_owned()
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

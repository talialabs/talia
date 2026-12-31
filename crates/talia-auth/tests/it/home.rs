//! The port that is open at home for the devices of the Talia Connect account alone: no other session
//! counts there, however good it is elsewhere, and nothing is used up by the try.

use axum::body::Body;
use axum::http::Request;
use serde_json::{Value, json};
use talia_app::ViaHome;
use talia_auth::ConnectDevice;

use crate::outage::asks;
use crate::proofs::{Phone, exchanging, renewing};
use crate::support::{Answer, Server, get_with, post};

const TOKEN: (&str, &str) = ("POST", "/oauth/token");
const SOCKET: &str = "/probe/rpc";

async fn at_home(server: &Server, mut request: Request<Body>) -> Answer {
    request.extensions_mut().insert(ViaHome);
    server.send(request).await
}

/// It is good, but not here.
fn is_elsewhere(answer: &Answer, what: &str) {
    assert_eq!(answer.status, 403, "{what}: {}", answer.body);
    let told: Value = serde_json::from_str(&answer.body).unwrap();
    assert_eq!(told["_tag"], "TaliaAccountOnlyError", "{what}");
}

/// What the account service gets for the phone.
async fn code(server: &Server, phone: &Phone) -> String {
    let key = phone.thumbprint();
    let device = ConnectDevice {
        key: &key,
        label: "Talia Connect",
        ask: false,
        link: "a link",
    };
    server
        .connect
        .connect_code(device)
        .await
        .unwrap()
        .credential
}

fn token_of(answer: &Answer) -> String {
    assert_eq!(answer.status, 200, "{}", answer.body);
    let answer: Value = serde_json::from_str(&answer.body).unwrap();
    assert_eq!(answer["token_type"], "DPoP");
    answer["access_token"].as_str().unwrap().to_owned()
}

/// `request` for a socket with a ticket of the phone's.
async fn socket(server: &Server, phone: &Phone, token: &str, id: &str) -> Request<Body> {
    let path = "/api/auth/websocket-ticket";
    let proof = phone.proof(server, &format!("{id}-ask"), ("POST", path), Some(token));
    let shown = format!("DPoP {token}");
    let shown = [("authorization", shown.as_str()), ("dpop", &proof)];
    let answer = server.send(post(path, &json!({}), &shown)).await;
    let answer: Value = serde_json::from_str(&answer.body).unwrap();
    let ticket = answer["ticket"].as_str().unwrap();
    let proof = phone.proof(server, &format!("{id}-use"), ("GET", SOCKET), Some(ticket));
    get_with(&format!("{SOCKET}?wsTicket={ticket}"), &[("dpop", &proof)])
}

#[tokio::test]
async fn a_device_of_the_account_gets_in() {
    let server = Server::unscripted().await;
    let phone = Phone::new();
    let proof = phone.proof(&server, "in", TOKEN, None);
    let asked = exchanging(&code(&server, &phone).await, Some(proof));
    let token = token_of(&at_home(&server, asked).await);

    let line = ("GET", "/api/auth/session");
    let proof = phone.proof(&server, "who", line, Some(&token));
    let shown = format!("DPoP {token}");
    let shown = [("authorization", shown.as_str()), ("dpop", &proof)];
    let me = at_home(&server, get_with(line.1, &shown)).await;
    let me: Value = serde_json::from_str(&me.body).unwrap();
    assert_eq!(me["authenticated"], true, "{me}");
    let opened = socket(&server, &phone, &token, "socket").await;
    assert_eq!(at_home(&server, opened).await.status, 200);
    // Copied along the way it is worth nothing.
    let copied = get_with(SOCKET, &shown);
    assert_eq!(at_home(&server, copied).await.status, 401);
}

#[tokio::test]
async fn nobody_else_does() {
    let server = Server::unscripted().await;
    let owner = server.sign_in().await;
    let cookie = [("cookie", owner.cookie.as_str())];
    is_elsewhere(&at_home(&server, get_with(SOCKET, &cookie)).await, "cookie");
    let ticket = server.ticket(&owner, "media").await;
    let media = || get_with(&format!("/probe/media?wsTicket={ticket}"), &[]);
    is_elsewhere(&at_home(&server, media()).await, "ticket");
    assert_eq!(server.send(media()).await.status, 200);
    assert_eq!(server.upgrade("", &cookie).await, 200);

    // Paired with a key of its own, which is as safe, but nobody of the account vouched for it.
    let paired = Phone::called("a paired phone");
    let token = renewing(&server, &paired).await;
    let opened = socket(&server, &paired, &token, "paired").await;
    is_elsewhere(&at_home(&server, opened).await, "paired");
    let renewal = |id: &str| asks(&token, &paired.proof(&server, id, TOKEN, None), false);
    is_elsewhere(&at_home(&server, renewal("home")).await, "renewal");
    assert_eq!(server.send(renewal("elsewhere")).await.status, 200);
}

#[tokio::test]
async fn a_pairing_code_does_not_count_there_and_is_not_spent() {
    let server = Server::unscripted().await;
    let phone = Phone::new();
    let code = server.code().await;
    let signed = |id: &str| Some(phone.proof(&server, id, TOKEN, None));
    let refused = at_home(&server, exchanging(&code, signed("home"))).await;
    is_elsewhere(&refused, "with a key");
    let refused = at_home(&server, exchanging(&code, None)).await;
    is_elsewhere(&refused, "without one");
    let answer = server.send(exchanging(&code, signed("elsewhere"))).await;
    token_of(&answer);
}

/// Whoever reads such a code on that network could be the first to use it.
#[tokio::test]
async fn a_code_is_made_there_only_for_the_key_of_whoever_asks() {
    let server = Server::unscripted().await;
    let phone = Phone::new();
    let proof = phone.proof(&server, "in", TOKEN, None);
    let asked = exchanging(&code(&server, &phone).await, Some(proof));
    let token = token_of(&at_home(&server, asked).await);
    let path = "/api/auth/pairing-token";
    let shown = format!("DPoP {token}");
    let asks = |id: &str, body: &Value| {
        let proof = phone.proof(&server, id, ("POST", path), Some(&token));
        post(
            path,
            body,
            &[("authorization", shown.as_str()), ("dpop", proof.as_str())],
        )
    };
    let for_anybody = [
        json!({}),
        json!({ "scopes": ["orchestration:read"] }),
        json!({ "access": "read-only" }),
        json!({ "access": "read-only", "purpose": "peer-link" }),
        // It is not asked for there.
        json!({ "access": "read-only", "purpose": "peer-link", "bindToSessionKey": true }),
    ];
    for (at, body) in for_anybody.iter().enumerate() {
        let refused = at_home(&server, asks(&format!("home-{at}"), body)).await;
        assert_eq!(refused.status, 403, "{body}: {}", refused.body);
        let refused: Value = serde_json::from_str(&refused.body).unwrap();
        assert_eq!(refused["_tag"], "TaliaUnencryptedError", "{body}");
        let elsewhere = server.send(asks(&format!("elsewhere-{at}"), body)).await;
        assert_eq!(elsewhere.status, 200, "{body}: {}", elsewhere.body);
    }
    let own = json!({ "bindToSessionKey": true });
    let made = at_home(&server, asks("own", &own)).await;
    assert_eq!(made.status, 200, "{}", made.body);
    let made: Value = serde_json::from_str(&made.body).unwrap();
    // Read along the way it is worth nothing.
    let code = made["credential"].as_str().unwrap();
    let another = Phone::called("another phone");
    let proof = another.proof(&server, "read", TOKEN, None);
    for proof in [None, Some(proof)] {
        let answer = server.send(exchanging(code, proof)).await;
        assert_eq!(answer.status, 401, "{}", answer.body);
    }
}

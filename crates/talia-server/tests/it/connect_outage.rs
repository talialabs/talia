//! A device of the account while the account service is out, with the real binary and through the
//! tunnel of its link: the parts that find that out, that let the device go on and that tell it so are
//! three features here, as they are for a person. The service is the stand-in of `connect_request.rs`.
//! The rules one by one are in `talia-auth` (`tests/it/outage.rs`), and the app's own half with a real
//! server is in the native client (`tests/it/connect/outage.rs`).
#![allow(clippy::unwrap_used)]

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::http::StatusCode;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::signature::Ed25519KeyPair;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use talia_store::rusqlite::Connection;

use crate::connect_hooks::{PERSON, opens};
use crate::connect_request::Service;
use crate::server::PATIENCE;
use crate::tunnel::{Answer, Bench, SHELL, Tunnel, paired, proof, public};

const DAY: i64 = 24 * 60 * 60;

/// What the service calls the phone of [`proof`].
fn thumbprint() -> String {
    let proof = proof("GET", "https://example.org", "any", None);
    let head = URL_SAFE_NO_PAD.decode(proof.split('.').next().unwrap());
    let head: Value = serde_json::from_slice(&head.unwrap()).unwrap();
    let key = &head["jwk"];
    let named = json!({ "crv": key["crv"], "kty": key["kty"], "x": key["x"], "y": key["y"] });
    URL_SAFE_NO_PAD.encode(Sha256::digest(talia_json::stringify(&named)))
}

/// The service says yes to the phone: the code that this server gives it for that.
async fn vouched(service: &Service, tunnel: &Tunnel, environment_id: &str) -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let (now, key) = (now.as_secs(), thumbprint());
    let claims = json!({
        "iss": service.address, "aud": format!("t3-env:{environment_id}"),
        "sub": "user_who_said_yes", "environmentId": environment_id,
        "jti": "the-yes", "nonce": "once", "iat": now, "exp": now + 300,
        "scope": ["environment:connect"], "clientProofKeyThumbprint": key, "cnf": { "jkt": key },
    });
    let head = json!({ "alg": "EdDSA", "typ": "t3-cloud-mint+jwt" });
    let [head, claims] = [head, claims].map(|part| URL_SAFE_NO_PAD.encode(part.to_string()));
    let signed = format!("{head}.{claims}");
    // The key of the stand-in.
    let signer = Ed25519KeyPair::from_seed_unchecked(&[1; 32]).unwrap();
    let signature = URL_SAFE_NO_PAD.encode(signer.sign(signed.as_bytes()));
    let note = json!({ "proof": format!("{signed}.{signature}") }).to_string();
    let json = [("Content-Type", "application/json")];
    let minted = "POST /api/t3-connect/mint-credential";
    let minted = tunnel.ask(minted, &json, &note).await;
    assert_eq!(minted.status, 200, "{}", minted.body);
    let minted = talia_json::parse(&minted.body).unwrap();
    minted["credential"].as_str().unwrap().to_owned()
}

/// The phone asks for its session to go on without the service.
async fn asks(tunnel: &Tunnel, token: &str, id: &str) -> Answer {
    let form = format!(
        "grant_type=urn:ietf:params:oauth:grant-type:token-exchange&subject_token={token}\
         &subject_token_type=urn:ietf:params:oauth:token-type:access_token\
         &requested_token_type=urn:ietf:params:oauth:token-type:access_token&connect_outage=1"
    );
    let proof = proof("POST", &public("/oauth/token"), id, None);
    let sent = [
        ("Content-Type", "application/x-www-form-urlencoded"),
        ("DPoP", proof.as_str()),
    ];
    tunnel.ask("POST /oauth/token", &sent, &form).await
}

/// The status that the phone's session is answered with.
async fn gets_in(tunnel: &Tunnel, token: &str, id: &str) -> u16 {
    let authorization = format!("DPoP {token}");
    let proof = proof("GET", &public(SHELL), id, Some(token));
    let sent = [
        ("Authorization", authorization.as_str()),
        ("DPoP", proof.as_str()),
        ("X-T3-Orchestration-Protocol", "2"),
    ];
    tunnel.ask(&format!("GET {SHELL}"), &sent, "").await.status
}

#[tokio::test]
async fn a_device_goes_on_through_the_tunnel_only_while_the_service_is_out_and_for_a_day() {
    let bench = Bench::new().await;
    let state = bench.home.state_dir();
    let service = Service::open(&state.join("environment-id")).await;
    let variables = service.variables();
    let variables = variables
        .each_ref()
        .map(|(name, value)| (*name, value.as_str()));
    let (well, said) = bench.talia(&["connect", "--for", PERSON], &variables).await;
    assert!(well, "{said}");
    *service.status.lock().unwrap() = "approved";
    let (server, tunnel) = bench.start().await;
    opens(&bench, &server).await;
    let environment_id = std::fs::read_to_string(state.join("environment-id")).unwrap();

    // The app asks for this only where the machine says that it can do it.
    let about = tunnel.ask("GET /.well-known/t3/environment", &[], "").await;
    let about = talia_json::parse(&about.body).unwrap();
    for name in ["connectOutageRenewal", "connectOutageTunnel"] {
        assert_eq!(about["capabilities"][name], true, "{name}: {about}");
    }
    let code = vouched(&service, &tunnel, environment_id.trim()).await;
    let token = paired(&tunnel, &code).await;
    assert_eq!(gets_in(&tunnel, &token, "at first").await, 200);

    // The service is there, also when it says no.
    *service.health.lock().unwrap() = StatusCode::UNAUTHORIZED;
    let answer = asks(&tunnel, &token, "it is there").await;
    assert_eq!(answer.status, 409, "{}", answer.body);
    assert!(answer.body.contains("TaliaConnectIsThereError"));

    *service.health.lock().unwrap() = StatusCode::BAD_GATEWAY;
    // Its last answer counts for a few seconds.
    let end = tokio::time::Instant::now() + PATIENCE;
    let mut number = 0;
    let answer = loop {
        number += 1;
        let answer = asks(&tunnel, &token, &format!("out {number}")).await;
        if answer.status == 200 {
            break answer;
        }
        assert_eq!(answer.status, 409, "{}", answer.body);
        assert!(tokio::time::Instant::now() < end, "{}", server.log.text());
        tokio::time::sleep(Duration::from_millis(200)).await;
    };
    let answer = talia_json::parse(&answer.body).unwrap();
    let left = answer["connect_outage_ends_in"].as_i64().unwrap();
    assert!((DAY - 600..=DAY).contains(&left), "{answer}");
    let next = answer["access_token"].as_str().unwrap();
    assert_eq!(gets_in(&tunnel, next, "without the service").await, 200);

    // A day later. The service's yes is as old as that then.
    let data = Connection::open(state.join("state.sqlite")).unwrap();
    data.busy_timeout(PATIENCE).unwrap();
    let change = "UPDATE talia_connect_yes SET said_at = said_at - ?1, ends_at = ends_at - ?1";
    assert_eq!(data.execute(change, [DAY * 1000]).unwrap(), 1);
    drop(data);
    for (which, token) in [("first", &*token), ("next", next)] {
        let answer = asks(&tunnel, token, &format!("a day later, {which}")).await;
        assert_eq!(answer.status, 401, "{}", answer.body);
        assert!(answer.body.contains("session_expired"), "{}", answer.body);
        let status = gets_in(&tunnel, token, &format!("in a day later, {which}")).await;
        assert_eq!(status, 401, "{which}");
    }
    server.stop().await;
}

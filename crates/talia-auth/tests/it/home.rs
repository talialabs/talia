//! The port that is open at home for the devices of the Talia Connect account alone: no other session
//! counts there, however good it is elsewhere, and only a pairing code is used up by the try.

use axum::body::Body;
use axum::http::Request;
use serde_json::{Value, json};
use talia_app::ViaHome;
use talia_auth::ConnectDevice;

use crate::outage::{asks, that_do_not, that_let_in};
use crate::proofs::{Phone, exchanging, renewing};
use crate::support::{Answer, Server, get_with, post};

const TOKEN: (&str, &str) = ("POST", "/oauth/token");
const SOCKET: &str = "/probe/rpc";

pub async fn at_home(server: &Server, mut request: Request<Body>) -> Answer {
    request.extensions_mut().insert(ViaHome);
    server.send(request).await
}

/// It is good, but not here.
pub fn is_elsewhere(answer: &Answer, what: &str) {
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

/// A ticket for the phone from `path`, asked for `at_home` or elsewhere.
async fn ticket(phone: (&Phone, &str), id: &str, path: &str, server: (&Server, bool)) -> String {
    let ((phone, token), (server, is_home)) = (phone, server);
    let proof = phone.proof(server, &format!("{id}-ask"), ("POST", path), Some(token));
    let shown = format!("DPoP {token}");
    let shown = [("authorization", shown.as_str()), ("dpop", &proof)];
    let asked = post(path, &json!({}), &shown);
    let answer = match is_home {
        true => at_home(server, asked).await,
        false => server.send(asked).await,
    };
    assert_eq!(answer.status, 200, "{path}: {}", answer.body);
    let answer: Value = serde_json::from_str(&answer.body).unwrap();
    answer["ticket"].as_str().unwrap().to_owned()
}

/// `request` for a socket with a ticket of the phone's.
pub async fn socket(server: &Server, phone: &Phone, token: &str, id: &str) -> Request<Body> {
    let path = "/api/auth/websocket-ticket/rpc";
    let ticket = ticket((phone, token), id, path, (server, false)).await;
    let proof = phone.proof(server, &format!("{id}-use"), ("GET", SOCKET), Some(&ticket));
    get_with(&format!("{SOCKET}?wsTicket={ticket}"), &[("dpop", &proof)])
}

/// The session's token of a phone that Talia Connect vouched for.
async fn of_account(server: &Server, phone: &Phone) -> String {
    let proof = phone.proof(server, "in", TOKEN, None);
    let asked = exchanging(&code(server, phone).await, Some(proof));
    token_of(&at_home(server, asked).await)
}

#[tokio::test]
async fn a_device_of_the_account_gets_in() {
    let server = Server::unscripted().await;
    let phone = Phone::new();
    let token = of_account(&server, &phone).await;

    let line = ("GET", "/api/auth/session");
    let proof = phone.proof(&server, "who", line, Some(&token));
    let shown = format!("DPoP {token}");
    let shown = [("authorization", shown.as_str()), ("dpop", &proof)];
    let me = at_home(&server, get_with(line.1, &shown)).await;
    let me: Value = serde_json::from_str(&me.body).unwrap();
    assert_eq!(me["authenticated"], true, "{me}");
    let opened = socket(&server, &phone, &token, "socket").await;
    let opened = at_home(&server, opened).await;
    assert_eq!(opened.status, 200, "{}", opened.body);
    let opened: Value = serde_json::from_str(&opened.body).unwrap();
    assert_eq!(opened["viaHome"], true, "{opened}");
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
async fn a_pairing_code_does_not_count_there_and_is_used_up() {
    let server = Server::unscripted().await;
    let phone = Phone::new();
    let signed = |id: &str| Some(phone.proof(&server, id, TOKEN, None));
    let owner = server.sign_in().await;
    for (id, how) in [("key", 0), ("plain", 1), ("scope", 2)] {
        let body = json!({ "scopes": ["orchestration:read"] });
        let cookie = [("cookie", owner.cookie.as_str())];
        let made = server
            .send(post("/api/auth/pairing-token", &body, &cookie))
            .await;
        assert_eq!(made.status, 200, "{}", made.body);
        let made: Value = serde_json::from_str(&made.body).unwrap();
        let code = made["credential"].as_str().unwrap();
        let sent = match how {
            0 => exchanging(code, signed(id)),
            1 => exchanging(code, None),
            // It does not have this one, which elsewhere leaves it good.
            _ => exchanging(&format!("{code}&scope=orchestration:operate"), None),
        };
        is_elsewhere(&at_home(&server, sent).await, id);
        // Whoever read it on the way there is too late, by the tunnel or beside the machine.
        for (at, proof) in [signed(&format!("{id}-read")), None]
            .into_iter()
            .enumerate()
        {
            let answer = server.send(exchanging(code, proof)).await;
            assert_eq!(answer.status, 401, "{id} {at}: {}", answer.body);
        }
    }
    // One that never went there is good.
    let code = server.code().await;
    token_of(&server.send(exchanging(&code, signed("elsewhere"))).await);
}

/// Whoever reads such a code on that network could be the first to use it.
#[tokio::test]
async fn a_code_is_made_there_only_for_the_key_of_whoever_asks() {
    let server = Server::unscripted().await;
    let phone = Phone::new();
    let token = of_account(&server, &phone).await;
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
        // For a key, but nothing shows that it is the one of whoever asks.
        json!({ "ownKeyThumbprint": Phone::called("another phone").thumbprint() }),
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

/// Everybody on that network can read one, for as long as it is good.
#[tokio::test]
async fn a_ticket_that_was_read_there_opens_nothing() {
    const MEDIA: &str = "/probe/media";
    let server = Server::unscripted().await;
    let phone = Phone::new();
    let token = of_account(&server, &phone).await;
    let another = Phone::called("another phone");
    for (at, (path, opens)) in [
        ("/api/auth/websocket-ticket", SOCKET),
        ("/api/auth/websocket-ticket", MEDIA),
        ("/api/auth/websocket-ticket/rpc", SOCKET),
        ("/api/auth/websocket-ticket/media", MEDIA),
    ]
    .into_iter()
    .enumerate()
    {
        let shown = (&phone, token.as_str());
        let ticket = ticket(shown, &format!("home-{at}"), path, (&server, true)).await;
        let address = format!("{opens}?wsTicket={ticket}");
        let by = |phone: &Phone, id: &str| {
            let proof = phone.proof(
                &server,
                &format!("{id}-{at}"),
                ("GET", opens),
                Some(&ticket),
            );
            get_with(&address, &[("dpop", proof.as_str())])
        };
        // Copied it is no good, neither there nor over the tunnel.
        let copies = [
            (get_with(&address, &[]), get_with(&address, &[])),
            (by(&another, "there"), by(&another, "elsewhere")),
        ];
        for (there, elsewhere) in copies {
            let there = at_home(&server, there).await;
            assert_eq!(there.status, 401, "{path} {opens}: {}", there.body);
            let elsewhere = server.send(elsewhere).await;
            assert_eq!(elsewhere.status, 401, "{path} {opens}: {}", elsewhere.body);
        }
        let own = at_home(&server, by(&phone, "own")).await;
        assert_eq!(own.status, 200, "{path} {opens}: {}", own.body);
    }
}

/// Elsewhere tickets are as upstream has them, and those that are good for anybody count only there.
#[tokio::test]
async fn a_ticket_for_anybody_does_not_count_there() {
    let server = Server::unscripted().await;
    let phone = Phone::new();
    let token = of_account(&server, &phone).await;
    for (id, path, opens) in [
        ("plain", "/api/auth/websocket-ticket", SOCKET),
        ("media", "/api/auth/websocket-ticket/media", "/probe/media"),
    ] {
        let ticket = ticket((&phone, &token), id, path, (&server, false)).await;
        let asked = || get_with(&format!("{opens}?wsTicket={ticket}"), &[]);
        let there = at_home(&server, asked()).await;
        assert_eq!(there.status, 401, "{path}: {}", there.body);
        assert_eq!(server.send(asked()).await.status, 200, "{path}");
    }
}

/// The answer would hold a code, a link or an address that is good for whoever reads it.
#[tokio::test]
async fn nothing_that_lets_somebody_in_is_made_over_a_socket_there() {
    let server = Server::unscripted().await;
    let mut session = Server::session("one");
    let scopes = "access:read access:write orchestration:read orchestration:operate settings:write";
    session.scopes = scopes.split(' ').map(str::to_owned).collect();
    for is_home in [false, true] {
        session.set_via_home(is_home);
        let may = |method: &str, payload: &Value| {
            let may = server.sessions.authorize(&session, method, payload);
            may.map_err(|error| format!("{error:?}"))
        };
        for (method, payload) in that_let_in() {
            let answer = may(method, &payload);
            if is_home {
                let refused = answer.unwrap_err();
                assert!(refused.contains("nothing encrypts"), "{method}: {refused}");
                assert!(
                    refused.contains("EnvironmentAuthorizationError"),
                    "{method}"
                );
            } else {
                assert_eq!(answer, Ok(()), "{method}");
            }
        }
        for (method, payload) in that_do_not() {
            assert_eq!(may(method, &payload), Ok(()), "{method}");
        }
    }
}
